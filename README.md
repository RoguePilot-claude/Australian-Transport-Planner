# Australian Transport Planner (ATP)

An Android app, written in Rust, that plans trips by train, tram (light rail), bus and ferry
and lets you choose where to change, comparing the options side by side. It started as the
Melbourne Train Planner (MTP) and now plans in **Melbourne, Sydney, Brisbane, Adelaide,
Perth, Canberra (light rail), Hobart or Auckland**: pick the city in Settings (see
[Cities](#cities)). In Melbourne it knows the Metro Tunnel
walking links (State Library to Melbourne Central, Town Hall to Flinders Street, Arden to
North Melbourne) and line switches such as Caulfield onto a Frankston train into the City
Loop. Those walks are timed platform to platform from how far you walk and how deep the
escalators go: 8 minutes between Flinders Street and Town Hall (as PTV's journey planner
says), 9 between Melbourne Central and State Library, and 8 between North Melbourne and
Arden. See `rust/core/src/links.rs`. Any other two train stations within 400 m of each
other get a walk too, estimated from the distance plus two minutes for the platforms, when
the timetable gives none. With the city's **walking map** (OpenStreetMap, downloaded with
the timetable) every walk between stops is timed along the streets and drawn on the map the
way you'd walk, and **Step-free** plans avoid steps and the stops and services the
timetable marks as not step-free (see [Walking and step-free](#walking-and-step-free)).
Nothing is set up for one trip: set your own **Home and work** in
Settings and any pair gets the same compared changes, walks, platforms, widget and alerts.

Status (19 Dec 2026): cities, ferries and the ATP name are new and Sydney and Auckland
have not been run against their real feeds yet (see [Cities](#cities)). Earlier: test build 55, from `main`, and the first that checks
GitHub for newer builds by itself. The core has 113 unit tests,
the router matches a brute-force reference on 16,000 random trips (`routercheck`), and
`planaudit` checks the app's plans on the real timetable for detours and repeated trips.
Builds 50 to 54 (the looks, the three widget sizes, the compact train card and the planner
fixes) have run on the emulator but not yet on a real phone, and the new widgets haven't
been seen on a home screen. Trams and buses have not been checked as closely as trains.

The app was first written in Kotlin. That version was removed in build 12; its last state is
kept on the `kotlin-final` branch.

- `docs/DATA_SOURCES.md`: where the data comes from, what needs a key, Metro Tunnel facts.
- `docs/DESIGN.md`: architecture and routing.

```
rust/core/     GTFS reader, timetable builder, Connection Scan router, planner,
               app session, live feed, stop names and ids, looks' colours,
               timetable age, widget text (+ tests)
rust/core/examples/  planbench (speed), planaudit (plans that make no sense),
               routercheck (router against a brute-force search)
rust/cli/      desktop check against the real timetable (`--bench` times it)
rust/android/  Android app: Slint UI in Rust (ui/app.slint, src/lib.rs), plus small
               Java classes for the three home-screen widgets, pinned-trip alerts
               and the weekly timetable update; emulator/ holds the emulator steps.
               The iPhone app is the same crate: src/ios.rs, and ios/ (build script)
.github/workflows/  android-release (tests, APK and iPhone .ipa, release), ios, emulator-test, bench
docs/          data sources and design notes
```

Key files, all under `rust/core/src/`: `router.rs` (Connection Scan), `planner.rs` (ways to
change, leave-after and arrive-by), `session.rs` (what each screen shows), `live.rs` (GTFS
Realtime), `look.rs` (the looks' colours), `names.rs` (stop ids and names).

## 1. Get the app on your phone

The **Android release** workflow (`.github/workflows/android-release.yml`) runs the tests,
builds the app for 64-bit ARM phones and publishes it as a GitHub release. Start it from the
Actions tab with **Run workflow**, or push a tag such as `v0.2.0` (a tag with a dash, like
`v0.2.0-test1`, makes a pre-release). On the phone, open the release page, download
**TrainPlanner-Rust-arm64.apk** and open it. It installs as "ATP" (short for Australian Transport Planner; builds before the cities came
in were called MTP and update in place).

From build 131 ATP is a new app (id `au.roguesoftware.atp`, a new signing key): Play Protect
kept flagging the old one (`au.trainplanner.rust`) after the part it objected to was taken out.
Build 131 can't update the old app, so uninstall the old ATP and install the new one; its
settings and saved trips don't carry over.

**Run workflow** on `main` publishes a pre-release called "Test build N", tagged `build-N`
(N is the workflow's run number), which is how every build so far has been released. Changes
go to `main` once `cargo test` passes and a test build follows; a change to the README or
docs alone needs no new build.

The workflow bakes N into the app (`TRAINPLANNER_BUILD`), and the app reads this
repository's releases from GitHub's API (no sign-in) about once a day when it opens. When a
higher `build-N` with an APK is out, the Plan tab (and the home screen in **One home
screen**) shows "Test build N is out" with **Download**, which downloads the APK inside the
app (with progress) and opens Android's installer, and **Not now**, which hides that
build's notice. The first time, Android asks to allow installs from ATP ("Allow from this
source"); come back and tap **Install**. Android confirms every install itself.
Settings > **App** says which build this is, has **Check now**, and **Look for new app
builds** turns the daily check off. Offline, the check fails quietly and tries again next
time. A build made by hand has no number and is never told about one. See
`rust/core/src/appupdate.rs` and `rust/android/src/appcheck.rs`.

Builds are signed with a test key kept in the repository secrets `ANDROID_KEYSTORE_B64`
(the PKCS12 keystore, base64) and `ANDROID_KEYSTORE_PASSWORD`, so each new build installs
over the last. Without them a throwaway key is used, and you have to uninstall before
installing the next build.

### Get the app on an iPhone

The iPhone app is the same Rust code and screens (`rust/android/src/ios.rs` is its iOS side,
see [Build it yourself](#4-build-it-yourself)). Each test build from **Run workflow** also
carries **ATP.ipa**, unsigned, for a tester to install with their own Apple ID (a free one
works) through a sideloading tool:

1. On a Windows PC or Mac, install [Sideloadly](https://sideloadly.io) (on Windows, also
   iTunes and iCloud from Apple's website, not the Microsoft Store).
2. Download **ATP.ipa** from the test build's release page.
3. Plug in the iPhone, unlock it and tap **Trust**. Drag ATP.ipa into Sideloadly, type your
   Apple ID and press **Start**.
4. On the iPhone, turn on **Settings > Privacy & Security > Developer Mode** (it restarts),
   then trust your Apple ID in **Settings > General > VPN & Device Management**.

With a free Apple ID the app runs for 7 days and then has to be installed again (Sideloadly
again, over the top: saved trips and the timetable stay), and an Apple ID can have 3 such
apps at once. A paid Apple Developer account would allow TestFlight instead.

What differs on the iPhone: alerts on the pinned trip come while ATP is open, and when it's
in the background the get-off alerts are booked as notifications at their timetabled times
(iOS doesn't let an app wake itself every couple of minutes for live delays). The weekly
timetable update happens when you open ATP on Wi-Fi. There's no home-screen widget yet
(WidgetKit needs an App Group, which a free Apple ID can't sign), and switching city asks
you to close ATP and open it again. **Import zip** reads a zip put in Files > On My iPhone >
ATP. The app's own update notice opens the release page in Safari, to download the next
ATP.ipa.

## Cities

Settings > **City** picks Melbourne (the default), Sydney, Brisbane and South East
Queensland, Adelaide, Perth, Hobart and Tasmania, or Auckland. Perth and Hobart are
**timetable only, not live**, and Settings says so. Each city keeps its
own timetable, saved trips, home and work, pinned trip and API key, so switching back finds
everything as it was; the look, the other settings and the street map are shared. Switching
starts the app again. Times are always the city's own (Perth, Adelaide, Brisbane and
Auckland keep their own clocks), whatever zone the phone is in.

| City | Timetable | Live delays | API key |
|---|---|---|---|
| Melbourne | Transport Victoria, one zip, no key | metro trains, trams, buses (buses only for trips that ride one) | Transport Victoria open data portal, for live info only |
| Sydney | Transport for NSW, a download per part (trains, metro, three light rail lines, ferries, buses) | trains, metro, light rail, ferries, buses (buses only for trips that ride one: that feed is too big to fetch every two minutes) | Transport for NSW Open Data Hub, **needed for the timetable too** |
| Brisbane and SEQ | Translink, one zip (trains, Gold Coast light rail, buses, ferries), no key | trains, light rail, ferries, buses (buses only for trips that ride one) | none: open feeds |
| Adelaide | Adelaide Metro, one zip, no key | everything | none: open feeds |
| Perth | the Public Transport Authority of WA (free from www.transperth.wa.gov.au), one zip, no key | none published | none |
| Canberra light rail | Canberra Metro's light rail zip from Transport Canberra (CC BY 4.0), no key; no buses | none published | none |
| Hobart and Tasmania | Tasmanian Government, one zip for all of Tasmania, no key | none published | none |
| Auckland | Auckland Transport, one zip (trains, buses, ferries), no key | trains, buses, ferries | Auckland Transport developer portal, for live info only |

For Sydney, add the key under **Live delays** in Settings first, then tap **Update now**.
Each city's key is kept on the phone only, in that city's folder. Sources, sizes and limits
are in `docs/DATA_SOURCES.md`; what differs between cities is all in
`rust/core/src/city.rs`.

Ferries are a fourth kind everywhere: in plans (a teal FERRY tag), on the map (their own
button and teal lines, which show only when the city has ferries) and as boats for live
positions. Melbourne's Queenscliff to Sorrento ferry is **not** in Transport Victoria's
timetable, so it can't be planned yet; see `docs/DATA_SOURCES.md` for how it could be added.

Not yet tried on real feeds: every city but Melbourne (this build machine can't reach the
agencies). The code is tested on small made-up timetables in
both layouts.

Canberra has its light rail only: Transport Canberra's full timetable, with the buses,
needs developer access that it gives to businesses, and its open bus download ran out in
July 2025. The open light rail timetable runs to 31 December 2026; see
`docs/DATA_SOURCES.md`.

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
  `Android/data/au.roguesoftware.atp/files/` on the phone (for example
  `adb push gtfs.zip /sdcard/Android/data/au.roguesoftware.atp/files/`), because the app has
  no Android file picker.

The Plan tab shows nothing about the timetable unless something is wrong: no timetable yet,
it has run out or runs out within 3 days, it is two weeks old, or it is an older trains-only
timetable. Then a warning card with **Open Settings** appears. The widget shows the same
warning.

**Plan with** on the Settings tab chooses trains, trams and buses (the default), trains and
trams, or trains only.

## 3. Use it

The app has four tabs: **Explore** (the map), **Plan**, **Pinned** and **Settings** (the
city styles keep their own apps' words for them: Map, Journey, Go and Menu in Auckland
style; Map, Trip planner, My trip and More in Sydney style; Explore, Map, Live and More in
Queensland style, where planning comes first).

- **Explore**: the map, with the train, tram, bus and ferry lines and a **Bikes** layer of
  bike paths (see [Map](#map)).
- **Plan**: **Train**, **Ride** or **Both** at the top (Train plans public transport, Ride
  riding all the way, Both rides with a train where it helps; Settings > Planning > How you
  get around picks which show), then From and To, then your **saved trips** under the
  boxes, then when, and **Plan**. The choice is kept for next time.
- **Pinned**: the trip you pinned, by train, a ride or both, with **Map** and, for a ride,
  **Navigate** (the riding screen with spoken directions; **Riding screen** once it's
  going) at the top.
- **Settings**: in groups (see [Settings tab](#settings-tab)).

Tap From or To and **Here** (where you are), **Home** and **Work** (once set) are offered,
then the last six stations and the last four places (addresses and spots on the map) you
planned with, before you type; type to search stations and tram and bus stops (stations
come first). Choose **Leave after** or
**Arrive by**, tap the time to pick it on a clock dial (hours, then minutes; its keyboard
button lets you type it instead), choose Today, Tomorrow or any
day the timetable covers with **Pick a date**, and press **Plan**. It shows the next three trains, one after another, each with its
quickest way to change on top and a line under it, "N other ways to change on this train",
that opens every other place to change from that train that gets you there within 30 minutes
of the fastest (Caulfield onto a Frankston train, the Metro Tunnel walks, Flinders Street
and so on), quickest first. Each option shows when it leaves and arrives, how long it
takes, its changes, waits and walks (as cards in most looks, as a table in the Old look). Tap an option's row and its
details open right under it (the top one is open after planning): a compact timeline with
each station and time, the platform to board and get off at, and an "N stops · M min" line
on each train, tram or bus that opens every stop on the way with its time (stops already
passed are dimmed). The **Map** tab shows the selected option full size.

With **Arrive by** it finds, for each place to change, the latest trip that still gets you
there by that time, latest leaving first.

- **Each trip shows once**: the walk to the first ride starts as late as it can, and options
  that ride the same trains are merged, so one bus no longer shows three times a minute
  apart. Planning keeps going until it has three different trains to show.
- **No detours**: a trip that walks twice in a row or comes back to a station it has already
  been at (such as North Melbourne, walk to Arden and straight back) is dropped. A trip's
  name lists every change it makes ("Change at Town Hall, walk to Flinders Street, then
  change at North Melbourne"); a walk between two stops with the same name, as on each side
  of a road, says "the other stop".
- **Stops by id**: saved trips, home and work, and recent stops keep each stop's timetable id
  beside its name, so a stop is never swapped for another with the same name. Stops that
  share a name with one more than 400 m away show their suburb.
- **Addresses and the nearest stop**: typing three letters or more in From or To adds
  "Search addresses for ..." (OpenStreetMap's Nominatim, only when tapped), which lists the
  stops near that address (on Ride and Both, the address itself goes in the box). **Here**
  under From and To plans from where you are (by train, from the stop nearest you).
  Stops offered near a place always include the nearest train station, and the nearest tram
  stop unless it is more than 2 km away.

- **Trams and buses**: legs are marked TRAM or BUS. Walks between a station and a stop
  nearby (up to 400 m) are added automatically. Change options are offered at train
  stations first.
- **Replacement buses** are orange: a BUS banner on the option, an orange bar and
  "Replacement bus" label on the leg, and an orange dashed line on the map.
- **Pin trip** (in an option's details) puts that trip on the **Pinned** tab, to follow
  while you're on it: when it leaves or how long until it gets in, one line on what to do
  next (where to board and on which platform, or where to get off and the next stop), the
  same compact timeline with the leg you're riding opened, live delays and alerts when it's
  today, and **Map** for its map. It's kept if the app closes, until half an hour after the
  trip arrives (a trip for a later day stays until then), or until **Unpin**, on the Current
  tab or in the pinned option's details.
- **Leaving near you** (on the Plan tab before you plan, and on the home screen in One
  home screen): the next few services from up to three stops around you, each with its
  distance, then the minutes until it leaves, its line, where it's going, the platform and
  live news ("+3", "On time", "Cancelled"). It uses your position only once you've allowed
  it (**Show what's leaving near me**, or Near me on the map) and updates every 30 seconds.
- **Line status** (under the pinned trip on the **Pinned** tab, and on the
  home screen in One home screen) lists every train line as Good service, trains running
  5+ min late, alerts or trains cancelled, with the alerts' headlines, worst first; trams,
  buses and ferries show only when there's news on them. It needs live info (your key or
  the ATP server) and gets fresh info when you open it, if what's kept is over two minutes
  old.
- **How full the train is**, where the live feed says: Sydney Trains predicts each carriage,
  so the trip's timeline shows a coloured box for each carriage, front first (green for
  seats, amber for standing room, red for very full) and "8 carriages, plenty of seats to
  standing room only", also beside the trip in the list. Melbourne's feed says how full a
  whole metro train is, shown in words. Auckland's and Brisbane's open feeds don't say, so
  nothing shows there.
- **Share** and **Calendar** (in an option's details) hand the trip to another app: Share
  opens the phone's share sheet with the trip as a message (each train, where to get off and
  when it gets in), Calendar opens your calendar app on a new event for it, in the city's
  time, for you to save.
- **Soonest, Fastest, Fewer changes, Less walking** above the results put the trains, and
  each train's ways to change, in that order. The choice is kept for next time.
- **Earlier trains** and **Later trains** step past all three trains shown: the next three
  after the last one, or the three before the first. Arriving by a time works the same way
  the other way round.
- **Leaves in N min** shows on each option when it's for today.
- **☆ Save trip** keeps the trip under From and To on the Plan tab, the same way whatever
  it uses: its two stops (or addresses or spots on the map) and whether it's by train, a
  ride or both (the row says "Ride" or "Ride and train"). Tap one to plan it that way at the
  time and day above, ⇄ for the way back, × to take it off. The last trip you planned is filled in
  when the app opens.
- The phone's **back button** goes back to the Plan tab (and closes the date picker or key
  box) before it closes the app.

### Live delays

Each option can show live delays, cancellations, changes you may miss because a train is
late, and service alerts for the lines and stations it uses. This comes from Transport
Victoria's GTFS Realtime feeds for metro trains, trams and buses (the bus feeds are asked
for only while a trip on screen rides a bus), through the ATP server, so no key
is needed. To ask Transport Victoria directly with your own free API key instead (the ATP
server is then used only when Transport Victoria doesn't answer):

1. Make a free account at https://opendata.transport.vic.gov.au and log in.
2. Open **My Account**, then **Profile**, then **API tokens**, and copy your key.
3. In the app, open the **Settings** tab, tap **Add API key** and paste it.

Planned works: the alerts the feeds publish ahead (buses replacing trains tonight, a line
closed on Saturday) show on the trips they touch, on today's plans and on any other day's,
as "Planned works on this trip", with the details under the option.

The key is kept in the app's private storage on the phone only; it is never in the code, the
repository or the APK. Live info shows on today's options, refreshes when you plan, with
**Refresh**, and every two minutes for an hour after planning. With a key, today's plans use
live times (a late train is moved, a cancelled one left out) and the map shows live trains.

### Settings tab

Settings are in eight groups, in this order, each setting one compact row (its name over its
choice; tap it for the list): **City and live info** (City, Live info and API keys, Update
live info by itself), **Planning** (How you get around, Plan with, Step-free trips, Show
change options up to, Time to change trains, Walking pace), **Riding** (What you ride,
E-scooter on trams and buses, Longest ride in one trip, Hills on bike routes, Riding to and
from stations; only when rides are offered), **Home and work** (Home and work, Home button
and widget go the way back from), **Alerts** (Get-off alert on the pinned trip, Alerts for
saved trips, Alerts about car parks), **Map** (Street map and place search, lines on the
map), **Look and icon** (Look, Dark mode, App icon) and **Timetable, walking map and app
updates** (Timetable, Update the timetable, Walking map, App, Look for new app builds). New
alert settings go under Alerts, and new planning ones under Planning. Each setting is
described below.

- At the top, the city and where its data comes from:
  - **City**: the city to plan in. Each keeps its own timetable, trips and API key.
  - **Live info and API keys**: live info comes from the ATP server
    (`https://atp-feeds.rogue-api.workers.dev`, built in; there's no address to type).
    **Add API key** adds your own key for the city: the app then asks the agency directly
    with it, and the ATP server only if the agency doesn't answer. **Remove** goes back to
    the server. **Refresh** fetches live info now.
  - **Update live info by itself**: every two minutes for an hour after planning, or only
    when you plan or tap Refresh.
- **Look**: how the app looks and where its tabs go.
  - **Network Navy** (the default): a navy band with the tab's name, Explore, Plan, Pinned
    and Settings along the bottom with icons, and each trip as a white card: when it leaves
    and how soon, when it gets in, its lines as labels in their own colours, then whether
    it's on time, the platform and where you change.
  - **Departure Board**: black and amber in capitals, like a station's board, with the
    next train big at the top and each trip's lines as a coloured bar too.
  - **Map First**: the map fills the top of the screen with Plan, Pinned, Explore and
    Settings under it in teal; drag the handle above them to make the map taller or
    shorter, and Map ↑ fills the screen with it.
  - **Aurora**: dark teal to purple, the next train in a ring that counts down the minutes,
    and the tabs floating at the bottom.
  - **Tabs at the bottom**: as Network Navy, in Android's own colours.
  - **One home screen**: the pinned trip, Where to?, the saved trips and the next trains on
    one page, with Back to it from everything else, in Android's own colours.
  - **Old look (tabs on top)**: the four tabs across the top and the options as a table,
    as the app first was.
  - **Purple Train**: from the purple app icon. A lavender page with white cards, a violet
    band at the top, the next train in a ring that counts down the minutes, and the tabs
    floating at the bottom.
  - **Rusty Robot**: from the rusty app icon. Charcoal with cream writing and rust orange,
    the next train big at the top as on a loco's panel, and the open tab marked in orange.
  - **Auckland style**, **Sydney style** and **Queensland style**: laid out and coloured
    like those cities' own transport apps (AT Mobile, Opal Travel and Translink), so people
    used to them find their way at once. None of those apps' names, logos or artwork are
    used.
    - Auckland style opens on the map, as AT Mobile does, with Journey, Go, Map and Menu
      under it, in deep navy and ocean blue with white cards.
    - Sydney style has Map, Trip planner, My trip and More along the bottom
      under a navy band, on light grey, and counts down the minutes on every trip, not
      only the first.
    - Queensland style has Explore (its planner), Map, Live and More along the bottom, in
      charcoal and orange. Live times show the minutes
      against the timetable beside each time, as Translink prints them: "+0" on time,
      "+3" late or "-1" early in red.
  The home-screen widgets take the look's colours too (see below).
- **Dark mode**: dark colours for the looks that are light: Network Navy, Map First, Tabs
  at the bottom, One home screen, the Old look, Purple Train and the three city styles.
  Departure Board, Aurora and Rusty Robot are always dark. **Off** (the default) keeps the
  light colours whatever the phone is set to, as the PTV app does; **On** keeps the dark
  ones; **Follow the phone** goes dark while the phone's dark mode is on. The street map
  stays light. The phone's status bar and buttons at the bottom get light icons over dark
  colours and dark icons over light ones, in every look.
- **App icon**: the icon on your home screen, Purple train or Rusty robot. Tap one and the
  app closes while the phone swaps the icon; open it again from the new one.
- **Home and work**: the two stations or stops you travel between most, picked from the
  list as you type, then **Save**. The widget and the home screen then show home to work,
  the Plan tab gets a **Home trip** button (home to work, or the way back; tap again for
  the other way), and the app opens on that trip. **Clear** takes them off.
- **Timetable**: what's saved and until when, **Update now**, **Import zip**, **Update the
  timetable** (weekly by itself, or only when you tap) and **Plan with**.
- **App**: which test build this is and what the last check found, **Check now**, and
  **Download** (then **Install**) when a newer build is out. **Look for new app builds**: daily when the app
  opens, or only when you tap Check now.
- **Home trip and widget go the way back from**: never, or from 11:00 to 15:00. From that
  hour home and work, the widget's trip, and the Plan tab when it opens on it, go the other
  way (home to work in the morning, work to home after). The widget's flip button still turns it
  round until the next switch.
- **Alerts about car parks**: show them, or hide alerts about car parks, car spaces or
  parking (by their headline, or by their text when the headline isn't about the services) (in the app, the widget and the pinned trip's notifications).
- **Show change options up to** 15, 30, 45 or 60 minutes slower than the fastest.
- **Time to change trains**: the timetable's minimum, or 2 or 5 minutes more.
- **Walking pace**: normal, or walks taking 125% or 150% of the usual time.
- **Step-free trips**: Any way, or Step-free (the same as the Step-free chip above Plan on
  the Plan tab). See [Walking and step-free](#walking-and-step-free).
- **Home-screen widget, Trip it shows**.

### Walking and step-free

- **Walking map** (Settings > Map): each city's footpaths, streets, paths and steps from
  OpenStreetMap, made each month by `.github/workflows/streets.yml` and published on the
  `streets` release. The app downloads it with a timetable it downloads (and with the
  weekly timetable update once it's a month old), or when you tap **Download walking map**.
  Then, once per timetable, it works out the walk between every two stops within 400 m of
  each other along the streets (a few seconds, kept in `walks.cache`), and plans with those:
  60 s to find the way plus the street distance at 1.2 m/s, and no walk at all where the
  street way is over 1 km (a river or a freeway between). Walks on the map follow the
  streets, a tapped stop's card says how far it is to walk there from the place you searched
  for or from you (and the map draws that walk), and stops near you or a place are listed by
  walking distance. Without the walking map, walks are the straight-line guesses as before. Map data
  © OpenStreetMap contributors, ODbL.
- **Step-free**: the chip above Plan (or Settings > Trips > Step-free trips). Plans leave
  out trips the timetable marks as not wheelchair accessible, don't get on or off at
  stations it marks as not step-free (trains still run through them; your own start and end
  are allowed, and said), and walk the step-free way (no steps, nothing marked not for
  wheelchairs). Each option says plainly where the timetable doesn't know ("Step-free
  access not known at …"), or that the city's timetable doesn't say at all, and names any
  live alert on the trip about a lift, escalator or ramp (Melbourne's lift outages come
  that way). Kerbs, lifts inside stations and gaps at the platform aren't in the data: check
  before you go.

### Bike and scooter routes

- **Ride and Both on the Plan tab** plan by bike, e-bike or e-scooter, offline on the city's
  street map (which since December 2026 carries a bike layer; download it again in Settings
  > Timetable, walking map and app updates if the app says it has none): Ride lists riding
  all the way, Both adds the trips below with a train where it helps. Train stays public
  transport only. **Settings > Planning > How you get around** (also asked on first open)
  offers Train, Ride and Both, public transport only (Train), or bikes only (Ride and Both). From and To on Ride can be a stop, an address (Search addresses under the
  box puts the address itself in it), **Where I am**, or any spot tapped on the map, whose
  card offers From here, To here and **Navigate here** (from where you are, planned and
  with voice directions started at once). Planning trains, a spot or an address lists the
  stops near it instead. Ride then lists:
  - riding all the way, four kinds: **Low stress** (off busy roads wherever another way
    exists, crossing them at traffic lights where it can), **Quieter** (bike paths and quiet
    streets first, a busier road for a while when it saves a lot), **Efficient** (fewer
    turns, road crossings, traffic lights and hills, so less stopping and starting) and
    **Fastest**; two that find the same way show once; listed by arrival with Soonest;
  - **Ride to a station and park**, then a train, tram or ferry from there (two stations;
    no buses, rail replacement buses included);
  - **Bike (or Scooter) on board**: ride to a station, take it on the trains (or ferries, or
    light rail) the city allows, and ride from where you get off (two ways), with the
    city's rules in a line. Never on a rail replacement bus.
  Each ride says how long, how far, how much climbing, what it rides on (bike paths, quiet
  streets, busier roads, main roads, footpaths, walking it, how much is unpaved), and draws
  on the map coloured by that. Where riding isn't allowed (steps, footpaths where the state
  doesn't allow it, ways marked no bikes, against a one-way street) the route walks it, and
  says so. Earlier and Later move a quarter of an hour. From a stop, the train (or tram,
  bus, ferry) from it is listed too. No option rides away from the start to catch a train
  back past it. Any of them pins like a trip by public transport, a ride on its own too: the
  Pinned view and the widgets show the ride with the train between. A ride over the longest
  ride setting isn't listed, nor a trip with a train that gets in more than ten minutes (or a
  quarter of the trip) after the best way. With Sections set to bikes only, nothing after a ride is a bus.
- **Navigate** (on the map under a bike or scooter option, on the Pinned tab for a pinned
  ride, and Navigate here on a map spot, planned on its own so the trip on Plan or Ride stays) opens the **riding screen**: the map follows you, turned the way you're going
  (Overview shows the whole route), the next thing to do in big writing with its arrow and
  distance, the street you're on, arrival time, distance left, speed, range left with a
  motor and a longest-ride setting, the train part of a ride and train trip, and "Off the
  route" while it finds a new way. Drag or pinch its map to look around (it turns north up
  and stays put); Re-centre goes back to following you. It darkens in the evening. Big buttons, for gloves:
  Mute, Overview, Screen on (keeps the screen from going dark) and End; Back goes to the
  map and Open brings it back, with directions going on. Directions are spoken turn by
  turn as you ride, with the screen off or the phone in a pocket on Android (a location
  service with its own notification and Stop button; music turns down while it speaks), and
  while ATP is open on iPhone. A crossing comes before the turn it leads to: "In 200 metres,
  cross Sydney Road at the lights, then turn left onto the Upfield bike path". It says each
  turn once ahead of it (about 20 seconds at your speed) and again just before (earlier for
  a crossing or getting off to walk), how far to the next turn after a long stretch, and
  where you have to walk the bike or scooter. Off the route for three fixes, it plans again
  from where you are. On a bike and train trip it guides the ride to the station, then goes
  on near the station you get off at. Street and path names come with the street map (a
  `names.bin` beside `bikes.bin`); paths without a name of their own take their signed
  route's ("Capital City Trail").
- **Settings > Riding**: **What you ride** (Bike, E-bike, E-scooter), **Longest ride in one
  trip** (no limit, or 5 to 40 km: with a motor each metre climbed counts as about 18 m of
  range; routes over it are listed saying so, and bike and train trips keep the riding in
  both ends within it), **E-scooter on trams and buses** (Melbourne with an e-scooter only;
  off unless chosen: the official rules say trains only, but people take them on trams and
  buses, and with it on, Scooter on board uses them, rail replacement buses included),
  **Hills on bike routes** (any way, or avoid them) and **Riding to
  and from stations** (Low stress, Quieter, Efficient or Fastest).
- **Rules followed** (December 2026). Riding on footpaths: allowed for adults in Queensland,
  SA, WA, Tasmania and the ACT, not in Victoria, NSW or New Zealand. Bikes on board:
  Melbourne and Adelaide trains (Adelaide asks a peak concession fare for the bike on
  weekdays before 9 and 3 to 6 pm); Sydney trains, Metro, ferries and light rail; Brisbane
  trains and ferries (not the G:link); Perth trains (not the peak direction in weekday
  peaks, so ATP leaves the whole peak out) and ferries; Canberra light rail; Auckland trains
  and ferries; Hobart's weren't found, so only parking there. E-scooters: Victoria roads up
  to 60 km/h and paths, not footpaths, trains yes (factory made); Queensland footpaths at 12
  km/h and local roads, trains and CityCats; WA footpaths at 10, local roads, trains and
  ferries; SA footpaths and shared paths at 10, local roads, no public transport; Tasmania
  and the ACT footpaths at 15, local roads, Canberra light rail; NSW private scooters only
  on private property, so none in Sydney. The map doesn't hold road speed limits, so "local
  roads up to 50 km/h" is taken as the quiet streets. Check signs and current rules.
- **How the bike layer is made** (`rust/streets`, monthly with the walking map): for each
  stretch, what it is to ride (bike path, footpath, road, walk, steps), how busy (a level of
  traffic stress, 1 to 4, from the speed limit, lanes, painted bike lanes and separated
  tracks; roads on signed bike routes count a step calmer), one-way for bikes, and rough;
  for each junction its height (Copernicus DEM GLO-30) and traffic lights. Roads with no
  footpath and bike paths closed to walkers join the map for bikes only; walks never use
  them. Melbourne's map went from about 9 to 10.8 MB with it.



### Map

Drag to move and pinch (or double-tap) to zoom, or use the +, − and Trip buttons (Trip fits the whole trip in). **Train** centres on the
train you're on or boarding next while live info shows it, and follows it; **Me** centres on
where you are. Only a
single quick tap picks a stop: drags, pinches and double-taps never do, and opening a stop's
card keeps the map where it was. Trains
follow the real track; trams and buses are drawn stop to stop.

- **Network map:** under the search box, **Street map** (the usual map) or **Network map**,
  then **Trains**, **Trams**, **Buses** or **Ferries** (the kinds the city has). The network
  map shows that kind's whole network, fitted to the screen, with every route in its own
  colour and routes that share a track or road side by side (more than five on one road show
  as one wide grey band). It's drawn from the city's own timetable: the agency's route
  colours where the timetable gives each route its own, otherwise a set of ATP's own, and
  no agency's map. The street map stays faintly underneath, only that kind's stops show,
  and a tapped stop's routes stand out over the rest. **Trip** fits the network again.
- **Stops:** every station shows as a blue dot; tram stops (green) appear once you zoom in a
  little and bus stops (orange) closer still. Tap a stop for its card, then **From here** or
  **To here** to plan with it. The card lists every train line, tram and bus route at the
  stop and the stops just around it (the other side of the road, and a station's tram stop
  and bus bays within 200 m), and the map draws those routes brighter, with all their stops,
  whatever the zoom or the side buttons. Tap a second stop on one of them and the card
  becomes "A to B" with **Plan this trip** (plans it on the Plan tab, at the time and day
  already there) and **Swap**.
- **Route lines:** train, tram and bus routes show as thin, light lines along their tracks
  and roads, in the colour of their stops (blue, green, red), and routes that share a track or
  road are merged into one line. Train lines always show; tram and bus lines show once you
  zoom in far enough to see their stops. The **Trains**, **Trams** and **Buses** buttons at
  the map's left show or hide each kind (with Trains off, the faint grey railway still shows
  under a planned trip). **Settings > Train, tram and bus lines on the map** picks how they
  look: *A shade for each route* (shared stretches a little deeper), *Deeper where more
  routes run*, or *Only the routes of a tapped stop*. Tapping a stop draws its routes
  brighter on a white edge, at any zoom, and fades the rest. The lines
  come from each part's `shapes.txt` and are kept with the timetable, so a timetable saved
  by an older build needs **Update now** once to get them.
- **Bikes:** with the street map's bike layer downloaded, a **Bikes** button joins Trains,
  Trams, Buses and Ferries at the map's left. It draws the bike paths (separated tracks and
  shared paths, from OpenStreetMap) as green lines under the train, tram and bus lines, once
  zoomed in as far as bus lines show (further out there are too many to draw quickly). Off
  until tapped; the choice is kept (`map_bikes` in settings.txt).
- **Pick a stop:** the **Map** button beside From and To opens the map at the stop already in
  the box, or at where you are, ready to tap one.
- **You:** with location allowed, a blue map pin (its tip on your spot) shows where you are, with a pale circle for how
  far off it may be, and follows you while the Explore tab (the map) is open (it stops when you leave the
  tab). The Explore tab (the map) asks for location with a short card the first time; if it was turned off,
  the card's **Open settings** goes to the app's page in Android's settings. The location
  stays on the phone.
- **Near me:** centres the map on you.
- **Live trains:** with live info on, your train and others on your lines show on today's
  map, the pinned trip's included. Their positions are asked for every 20 seconds while the
  map shows them; the feed gives where a train was when it last reported, so the note under
  the map says how old your train's position is once it's 20 seconds or more. Trains glide
  between updates and are drawn as triangles (trams squares, buses pentagons) pointing the
  way they're heading.
- **Train card:** tap a train for a compact card, only as tall as it needs: its line in the
  line's colour, where it's going, how late it is, where and when it ends and how many stops
  are left, its cars (the label the positions feed gives) and how fresh its position is, and
  its next stops with their platforms. The map keeps the tapped train in the middle of the
  space the card leaves and follows it until you drag the map. The live feed doesn't give a
  run number or the type of train, so the card can't show them.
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

Long-press the home screen, tap **Widgets**, find **ATP** and drag one of its three
sizes onto the screen:

- **Next departure** (small, 2 × 1, stretches to 3 × 2, once called Next train): the next
  train, tram, bus or ferry's time, big, with how long until it leaves, when it gets in, the
  platform and the one after.
- **Next departures** (medium, 4 × 2, once called Next trains): the next three, one row each: when it leaves and
  gets in, the quickest way to change, the platform, and a badge with how long until it leaves.
- **Departure board** (large, 4 × 4, or 4 × 3 showing fewer): the next six, as Next
  departures shows them.

The widgets work in every city: they use the city chosen in Settings, its timetable, its
clock and its live info (a pinned trip's bus delays too, where the city's bus ids say
they're buses). Each city keeps its own saved trips, so after switching city the widgets
show that city's home and work or saved trip.

Badges turn green, amber or red with live news when a key is set. The widgets show home to
work once they're set in Settings; **Trip it shows** there picks a saved trip instead. They
also show the timetable warning when it's out of date. Tap ⇄ to flip the direction (every
widget flips together) and ↻ to update; they also update themselves about every 30 minutes.

The widgets take the colours of the look chosen in Settings and change with it: Network
Navy's pale page and white cards, Departure Board's black and amber in capitals, Map First's
white and teal, Aurora's dark gradient with see-through cards, Purple Train's lavender and
white, Rusty Robot's charcoal with orange headings, Auckland style's navy and ocean blue,
Sydney style's navy on grey, Queensland style's charcoal and orange. Tabs at the bottom, One
home screen and Queensland style follow the phone's light or dark colours, picked up at the widget's next update (a tap
on ↻ does it at once); the Old look keeps the widget dark, as it first was. Android widgets
can't change their font, so Departure Board's widget isn't in the board's typewriter font.

While you have a trip pinned, the widgets follow that trip instead: what to do next (where
and when to board, or where to get off and the next stop), when it leaves or gets in, and
where you change after that. From half an hour before it leaves until it arrives, it updates
about every minute (Android may hold these back a little to save battery). Once the trip is
over, or you unpin it, the widgets go back to the saved trip. Next departure shows only when
the trip leaves or gets in and the next step.
Tapping a widget while a trip is pinned opens the app on the **Pinned** tab, whichever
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
border and a warning, and the Pinned tab shows a red **This trip needs a new plan** card
with the best new way, found by itself from where the trip broke (the station of that
train, from when you'll be there). **Choose a new way** plans it on the Plan tab from there,
with every way to change and the Soonest, Fastest, Fewer changes and Less walking choices,
as for any trip; **Pin the suggested way** pins the one on the card in one tap. The card
and the notification also give that next one on the same way, in the same short line.

Every change on a trip shows its backup too, in one short line under the train you change
onto: "Next train 15 min later · arrives 09:25" (or tram, bus or ferry).

### Get-off alert

Pinning a trip also sets a get-off alert, with or without an API key: a notification that
buzzes a few minutes before each stop where you leave a train, to change or at the end of
the trip ("Get off at Arden to change", with the platform and what comes next, or "Your
stop is next"). It follows the live times when there are some, so a late train's alert
waits for it. Settings > **Get-off alert on the pinned trip** picks 2, 3 or 5 minutes
before, or Off. It's worked out from times, not your location. To come on the minute
while the screen is off, the phone has to allow the app exact alarms (Settings > Apps >
Special app access > Alarms and reminders); without that Android can hold it back a few
minutes.

### Alerts for saved trips

At the times you usually travel, the app also watches your saved trips (home to work first,
once set) and sends a notification when the next train of one is cancelled, running 3 or
more minutes late or has a service alert, as AT Mobile, Opal Travel and Translink do.
Settings > **Alerts for saved trips** picks when: weekday mornings 6-10 and evenings 3-7
(the default; evenings look at each trip the way back), mornings only, evenings only,
every day 6 am to 10 pm (as saved until noon, the way back after), or Off. It looks about
every 10 minutes while a window is open, needs live info, and only sounds when the news
changes. A restart of the phone stops it until the app is next opened.

### Accessibility

Every look follows the phone's font size (Settings > Display > Font size), up to 1.4 times
normal; the bars and buttons grow with the text so nothing gets cut off. Every button, tab
and card has a name a screen reader can read out (a test checks all of them, in all 12
looks), and text and buttons meet the WCAG AA contrast level in every look, light and dark
(another test checks that). Slint, which draws the app, passes those names to Android's
screen reader; that part hasn't been tried with TalkBack on a phone yet.

For now the Android builds leave out the part that hands the app's screens to TalkBack
(Google Play Protect flags builds that have it), so TalkBack can't read the app's own
screens. That part is kept in `rust/android/java-talkback/` for a public release:
`ATP_TALKBACK=1 rust/android/build-apk.sh` builds with it.

## 4. Build it yourself

Desktop check (needs [rustup](https://rustup.rs)):
```
cd rust
cargo test
cargo run --release -p trainplanner-cli -- ~/Downloads/gtfs.zip Westall Upfield 08:00 2026-12-14
```
It prints one block per way of making the trip, quickest first. `--bench` times the
planner instead. `--via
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
adb install rust/target/release/apk/AustralianTransportPlanner.apk
```
cargo-apk can't add Java code, so `build-apk.sh` rebuilds the APK around cargo-apk's native
libraries with the SDK's aapt2, javac, d8, zipalign and apksigner, adding the widget and the
timetable job from `rust/android/java/`. It signs with `~/.android/debug.keystore` unless
`CARGO_APK_RELEASE_KEYSTORE` is set.

iPhone app (needs a Mac with Xcode, and rustup's iOS targets):
```
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
rust/android/ios/build-ios.sh sim       # rust/target/ios/sim/ATP.app, for the simulator
rust/android/ios/sim-test.sh            # opens it in an iPhone simulator and takes screenshots
rust/android/ios/build-ios.sh device    # rust/target/ios/device/ATP.ipa, unsigned
```
The crate is a `cdylib` for Android, so `build-ios.sh` builds it as a static library
(`cargo rustc --crate-type staticlib`) whose `main` (in `src/ios.rs`) clang links into the
app, with Slint's winit backend drawing with Skia on Metal. `src/ios.rs` takes the calls the
app makes to its Java classes (`widget::call_static` and the rest) and does them with UIKit,
Core Location, User Notifications and EventKit. The **iOS build** workflow does all three
after each change on main; the **Android release** workflow adds ATP.ipa to each release.

Walking map for one city, from an OpenStreetMap extract of its area (`osmium extract -b
<City::viewbox as west,south,east,north>`), and what it changes on a timetable:
```
cargo run --release -p trainplanner-streets -- melbourne melbourne.osm.pbf 2026-12-18 melbourne.streets.zip --bench 20000
cargo run --release -p trainplanner-core --example streetwalks -- gtfs.zip melbourne.streets.zip
```

Checks on the real timetable (give the zip or a saved `feed.cache`):
```
cargo run --release -p trainplanner-core --example planbench -- feed.cache     # planner speed + a digest of every result
cargo run --release -p trainplanner-core --example planaudit -- feed.cache     # detours, double walks, repeated trips
cargo run --release -p trainplanner-core --example routercheck -- gtfs.zip 2026-12-14 2026-12-20
cargo run --release -p trainplanner-core --example feedstats -- feed.cache      # trips, stop times, patterns and their memory
```
The **Planner bench** workflow (Actions tab) runs these on the real Victorian timetable,
plus the start-up steps and memory from a saved `feed.cache`.
Run `planbench` before and after a speed change: the digest must match. The **Emulator test**
workflow (after each change to the app on main, or by hand from the Actions tab) runs the app
on an Android emulator, first through `rust/android/emulator/keyboard.txt` (taps text boxes
and fails if the keyboard goes down), then `rust/android/emulator/steps.txt`, and keeps the
screenshots; **Planner bench** times the planner on the real timetable.

`cargo test` also runs `rust/ui-test`: the app's screens built for the computer with Slint's
testing backend (it needs fontconfig, `libfontconfig1-dev` on Debian). It taps every text box
in every look and fails if one loses the keyboard, checks Back, and fails when `app.slint` has
a text box on a screen its `SCREENS` list doesn't name (add the new box there). The release
workflow runs it before each build.

### App icons

Each app icon is a folder in `rust/android/icons/` plus one line in
`rust/android/icons/icons.txt` (`id | Name`; the first line is the icon a new install
starts with). To add one:

1. Make two square pictures, 108 dp across (1080 × 1080 px is plenty), and put them in
   `rust/android/icons/<id>/` (id in a–z, 0–9 and `_`):
   - `foreground.png`: the picture and the ATP text, see-through around them. Phones show
     only the middle two thirds (72 dp) and cut it to a circle, squircle or rounded square,
     so keep everything that matters inside the middle 66 dp circle.
   - `background.png`: fills the whole square, nothing see-through.
2. Add `<id> | <Name>` to `icons.txt`.
3. Run `python3 rust/android/icons/make_icons.py` (needs Pillow). It writes the layers at
   every density into `rust/android/res/mipmap-*/ic_mtp_<id>_fg.png` and `_bg.png`, the
   adaptive icon `res/mipmap-anydpi-v26/ic_mtp_<id>.xml`, and `icons/<id>/preview.png`,
   the picture Settings shows, and `rust/android/ios/icons/<id>.png` for the iPhone (where
   `build-ios.sh` makes the first icon the app's own and the others iOS's alternate icons).
   Commit them all.

That's all: `build.rs` reads `icons.txt` for Settings > App icon, and `build-apk.sh` adds a
launcher alias of the app named `.Icon_<id>` for each icon, the first one turned on.
`AppIcons.java` turns on the chosen one and turns the others off. Once an icon has been in a
build, keep its id: renaming or removing it takes the app off the home screen of anyone
using that icon.

## Licence of the data

Timetable data: Transport Victoria, Creative Commons Attribution 4.0.

Walking maps: map data © OpenStreetMap contributors, under the Open Database Licence (ODbL)
1.0. The street map files on the `streets` release are made from it and are offered under
the ODbL too; the app credits OpenStreetMap in Settings > Map.

Heights for bike routes: made from the Copernicus DEM GLO-30, © DLR e.V. 2010-2014 and ©
Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the European Union and
ESA; free to use, commercially too, with this credit.
