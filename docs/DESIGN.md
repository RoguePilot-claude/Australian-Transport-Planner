# Design

## Goal

Plan trips by train, tram, bus and ferry in Melbourne, Sydney or Auckland, and compare
where to change, side by side:
arrival time, waiting, walking and number of changes. Works offline once the timetable is
saved. Knows the Metro Tunnel walking links.

The app was first written in Kotlin (Jetpack Compose and Room); that version was removed
in build 12 and its last state is on the `kotlin-final` branch.

## Modules

```
rust/core/     No Android. GTFS reader (handles the Victorian zip-in-zip layout), service
               calendar, timetable builder, Connection Scan router, planner (pinned
               interchanges, suggestions, comparison), live feeds, journey map, app
               session, settings, saved trips, recent stations, timetable age, widget
               text, stop index and search, map tile maths, place-search request and
               answer parsing. Fully unit tested.
rust/cli/      Desktop check against the real timetable.
rust/android/  The Android app: Slint UI and app logic in Rust (src/, ui/app.slint), plus
               small Java classes in java/: the home-screen widgets (three sizes, in the
               chosen look's colours from core/src/look.rs), the job that updates
               the timetable in the background, and Locator (location for Near me).
```

Keeping the core free of Android means it builds and tests on any PC, and the same code
runs in the app, the widget and the background job.

## Cities

`core/src/city.rs` holds everything that differs between cities: the timetable source
(Victoria's zip of numbered folders, or a list of plain GTFS parts each with an id prefix
and a fixed mode, or one whole-network zip whose modes come from `route_type`), the live
feeds with the prefixes their ids get (`live::read_feed_prefixed`), how the key is sent,
the clock (`core/src/tz.rs`), the map's start, the place search area, and the walking
links (Melbourne's only). A stop's kind on the map comes from what calls at it, so a
whole-network zip needs no prefixes. The app keeps each city in its own folder
(`City::dir`: Melbourne's is the app's own folder, as before) and the city in use in
`city.txt`; widgets, notifications and the timetable job read it each time they run.
Switching city writes `city.txt` and restarts the app (`Restart.java`).

### The ATP server, or your own key

The app asks the ATP server (`city::DEFAULT_SERVER`, the Cloudflare Worker in
docs/SERVER.md) unless the person adds their own free API key for the city under Settings >
Live info and API keys (kept in the city's folder). There's no address box and no choice
any more: Rogue asked on 19 Dec 2026 for just Refresh and a way to add your own keys. The
server is ours: it holds the keys, fetches each city's live feeds every 15 to 30 seconds
and the timetables weekly, and answers every phone, so a few thousand calls a day per city
cover any number of people and no key ships in the APK. Builds 66 to 68 kept a typed
address in `feed_server.txt` and a `feed_source` choice in settings.txt; both are now
ignored (the setting is still read and written so older files load).

Every timetable and live request goes through one function, `fetch` in
`android/src/lib.rs`, with `City::fetch_url` and `City::headers`: through a server a
request becomes `<server>/<city id>/<agency host>/<path>` (the agency's own path, so the
server can pass it on or answer from its cache) with no key. With the person's own key,
the request goes to the agency first, with the key, and to the server only if the agency
doesn't answer. Without one, it goes to the server, and to the agency directly if the
server doesn't answer and the request needs no key (an open timetable or open feed). Before
selling, check each agency's terms for commercial use and credit (Victoria's and NSW's
data are believed to be CC BY; Auckland's terms not checked).

## Data flow

```
Transport Victoria gtfs.zip (download or import)
   │  streamed; folders 2 (metro train), 3 (metro tram) and 4 (metro bus) copied out,
   │  connection closed
   ▼
Feed::read_parts: each part read, ids prefixed ("tram:", "bus:"), one Feed
   │  saved as feed.cache (bincode, ATPFEED3) + timetable_info.txt (when, dates, format)
   ▼
Session: per day, on demand, Timetable::build_with(feed, day, links, modes)
   │  active services for the day (and the day before, for trips after midnight)
   ▼
Planner::compare / Planner::via ──► Slint screen, map, widget
```

- **Download** streams the zip and copies out only the three metro parts at network
  speed, then reads them; the 300 MB download never sits on the phone.
- **Stop times by pattern** (`gtfs::StopTimes`): trips that call at the same stops with
  the same gaps share one list of times, and each trip keeps its pattern and first
  departure. Melbourne's 20.7 million stop times are about 23,000 patterns, so the saved
  timetable is 56 MB rather than 280 MB and the app takes about 190 MB after start rather
  than 430 MB (bench, 19 Dec 2026). A version 2 file (`MTPFEED2`, a list per trip) still
  loads and is saved again in the new layout. The app, the widgets and the alerts run in
  one process and share one copy (`widget::load_shared`).
- **Out of sight**: the app's timers (live info, train positions, location, the map's
  glide) stop on Android's pause and start again on resume (`on_android_event`).
- **Alerts after a restart**: `BootAlerts.java` sets the pinned trip's and saved trips'
  alerts going again after a reboot, an app update or a change to the exact-alarm
  permission. Only a get-off alert asks for an exact alarm.
- **Background update**: `TimetableJob` (a JobService) runs about daily on an unmetered
  network with the battery not low, and calls the Rust `nativeUpdate`, which downloads a
  new timetable once the saved one is 7 days old, or saved by an older app (format 1 was
  trains only). A lock stops the app and the job writing at the same time; the cache is
  written to a temporary file and renamed. The app notices the new file within 30 seconds
  and loads it. `freshness.rs` decides when to update and what to warn.
- **New app builds**: the release workflow sets `TRAINPLANNER_BUILD` to its run number
  (also the `build-N` tag), baked in with `option_env!`. `appcheck.rs` asks GitHub's
  releases API at most every 20 hours on launch (and on Check now), and
  `core/src/appupdate.rs` picks the highest non-draft `build-N` with an APK on github.com,
  keeps what it saw in `update_check.txt` (when, which build, its links, and a build put
  off with Not now), and words the notice. Download streams the APK into
  `files/updates/` (checked to be a whole zip), then `AppInstaller.java` opens Android's
  installer on it through `UpdateFiles.java`, a small private content provider (the app
  has no androidx FileProvider). Without "install unknown apps" allowed it opens that
  setting instead. Old downloads are deleted on the next start.
- **Per-day timetable**: platforms are grouped under their parent station so "Flinders
  Street" is one place. Trams and buses add a lot of connections; the router stays fast
  because it is one pass over them.
- **Trams and buses**: the mode comes from the feed's folder (a replacement bus in the
  train feed stays a train-network bus). Each tram or bus stop gets walks to served stops
  and stations within 400 m (nearest 30), and a 60 s change time. Only trains follow the
  real track on the map.

## Routing

### Connection Scan Algorithm (CSA)

Every train hop between two stops is a "connection". Sorted by departure, one pass finds
the earliest arrival at every station. Rules:

- staying on the same train needs no change time,
- changing at one station needs `minChangeSeconds` (default 3 min, or the feed's
  `transfers.txt` value),
- walking links are footpaths: arrive at Melbourne Central, and State Library becomes
  reachable 4 minutes later. The walk time already allows for the change, so you can
  board as soon as you walk in.

Each station keeps its best label per number of trains ridden (0, 1, 2 … up to 10, the
"rounds" of RAPTOR), and within a round a station is ranked by when you are **ready to
board** there, not by when you arrive. Both matter on the real timetable:

- A train arriving at Flinders Street at 14:57 is ready at 15:00 (3 minute change);
  walking in from Town Hall at 14:59 is ready at 14:59 and catches the 14:59 Lilydale
  train. Ranking by arrival kept the 14:57 train and lost the earlier connection: on
  16,000 random trips over four days the first router arrived later than necessary on 10.
- Changing to a Williamstown train reaches North Melbourne at 18:17; walking from Arden
  gets there at 18:19. Both catch the 18:30 bus, but a single label per station kept only
  the first, so "Fastest" showed two changes where one would do. With rounds, the earliest
  arrival is reported with the fewest trains (163 of those 16,000 trips now have fewer).
- Equal times go to the label with less walking, so a tie doesn't pick a pointless walk
  such as State Library to Melbourne Central and back.

Every label points straight at the ride (and walk) that produced it, so rebuilding the
legs is exact and takes at most one step per train.

`rust/core/examples/routercheck.rs` checks the router against a slow but simple reference
search (Dijkstra on ready time, riding every later train) on thousands of random trips
from a real feed; run it after any router change.

### Trains that carry on as another line (in-seat transfers)

The Victorian feed splits every Metro Tunnel train at Town Hall: a Cranbourne or Pakenham
trip ends there and a separate Sunbury trip starts on the same platform at the same
minute (and the other way round). `transfers.txt` joins the two halves with
`transfer_type` 4, "stay in your seat" (about 14,300 rows, all of them in-seat links).
The builder follows these links and builds each chain as **one** router trip, so riding
Westall to Arden is one train, not a change at Town Hall. Every hop keeps the line it
runs as (`Connection.line`), so the trip still shows "Cranbourne train ... becomes
Sunbury at Town Hall", a pinned "Sunbury train" still means a Sunbury hop, and "switch
line" suggestions skip lines you can reach without changing.

Without this, State Library and Arden were not reachable from Westall without a
"change", so the State Library/Melbourne Central and Arden/North Melbourne options never
appeared for Westall to Upfield.

### Pinned interchange ("change at Flinders Street")

`Planner::via(origin, destination, time, &[Interchange { alight, board, .. }])` runs CSA twice:
earliest arrival at `alightAt`, then add the walk (or the change time if the same
station), then earliest arrival from `boardAt` to the destination. Because you can always
wait at a station, this two-step search gives the true earliest arrival for that
interchange.

### Pinning a line, and more than one change

An `Interchange` can carry `board_line`, the line the next train must be on (and the
search may not walk off to another station before boarding it). "Change at
Caulfield" alone could just mean the next tunnel train; "change at Caulfield, Frankston
train" forces the switch into the City Loop. `Planner::via` takes a list of interchanges
and chains the searches, so "Caulfield (Frankston), then Flinders Street" works. The part
after the last pinned change is free, so it may add one more change where needed.

### Ties

When two routes arrive at the same time, the router returns the one with the fewest
trains, then the least walking. Walking is compared label by label, not over the whole
trip, so it is a tie-break rather than a promise: a route that walks to a stop a minute
earlier than a train gets there wins even if both catch the same next train.

A pinned first line ("onto a Craigieburn train at North Melbourne") must be the first
train, with no walk before it; if that train heads away from the destination, the honest
answer is out and back, and the router gives it.

### Suggestions and comparison

`suggest_interchanges` finds stations where a train from the origin meets a train to the
destination, plus walking links between such stations, plus "switch line" changes: a
station on the way where a line that doesn't serve the origin leaves (Caulfield onto a
Frankston train). For Westall to Upfield that's State Library/Melbourne Central, Town
Hall/Flinders Street, Arden/North Melbourne and Caulfield onto Frankston. Switch-line
rows that find no trip, or arrive more than 45 minutes after the fastest, are dropped.
With trams and buses, "switch line" suggestions are made for train lines only, train
stations come first, and the list is capped at 40.
Rows are sorted by arrival, then number of changes, then label (so the order is stable).
`compare` returns "Fastest" first, then one row per interchange sorted by arrival; a
row identical to the fastest trip is kept and flagged so you still see it.

### Walks along the streets (the walking map)

Walks between stops used to be guesses: 1.3 times the straight line at 1.2 m/s plus a
minute. With the city's **walking map** they are measured along the streets, and drawn on
the map the way you would walk.

- **Where it comes from**: OpenStreetMap. `.github/workflows/streets.yml` downloads
  Geofabrik's Australia and New Zealand extracts each month, cuts out each city's area
  (`City::viewbox`) with osmium, and `rust/streets` (`make-streets`) keeps the ways a person
  can walk on (footpaths, paths, steps, pedestrian streets and ordinary streets; not
  motorways, foot=no or private ways), joins them at junctions, simplifies each stretch's
  shape to 1.5 m for drawing and drops pieces cut off from everything else. The files go on
  the `streets` pre-release as `<city>.streets.zip`.
- **Why offline, not a routing service**: a plan looks at hundreds of walks between stops,
  every walk is needed again on each plan, and the app must work without a signal; a free
  online router (OSRM's demo, openrouteservice) would mean thousands of requests per
  timetable, rate limits, a key and terms to agree to, and no answer underground. The file
  is a few MB to tens of MB per city (see the workflow's summary for each), downloaded once a
  month with the timetable.
- **Format** (`core/src/streets.rs`): junctions in millionths of a degree, each stretch's
  two ends, length, flags (steps, wheelchair=no, wheelchair=yes, rough surface, incline over
  8%) and drawing points, stored as differences with varint bincode in a deflated zip.
- **On the phone** (`android/src/walking.rs`): downloaded with a timetable that was just
  downloaded (and by the background job when it is a month old), or from Settings > Map.
  Once per timetable, `StreetWalks::compute` searches out from every stop (Dijkstra over
  the junctions, reusing its lists between searches) to the stops within 400 m in a straight
  line, and keeps the street distance up to 1 km, and the step-free one, in `walks.cache`.
  The timetable builder then times those walks as 60 s + metres / 1.2 m/s (plus two minutes
  between platforms for two train stations); a pair over 1 km apart by street (a river or a
  freeway between) gets no walk. Without the map, the old guess stays.
- Walks on the map, and the walk from a place found or from you to a tapped stop, are found
  with one search each (`streets::walk_between`), and the Nearest list sorts by walk.
- OpenStreetMap's licence (ODbL) asks for credit, which Settings > Map gives, and for the
  street map files themselves to be offered under the ODbL, which the release says.

### Bike and scooter routes

ATP's own take on the bike planners people use (Arevo's faster and quieter routes, AusBUG's
low-stress routing and climbing, Komoot's way and surface breakdown), built on the same
offline street map as walking:

- **The layer** (`core/src/bikes.rs`, made by `rust/streets`): a second zip entry,
  `bikes.bin`, beside `streets.bin`, so builds before it read the walking map as before. Per
  edge one byte: stress 1-4 (a level of traffic stress from maxspeed, lanes, `cycleway=lane`
  and `track`; roads on `route=bicycle` relations a step calmer), kind (bike path, footpath,
  road, walk, steps), rough, one-way for bikes (`oneway`, `oneway:bicycle`, contraflow).
  Per node its height in decimetres (Copernicus DEM GLO-30, bilinear; nodes only on bridges
  and tunnels filled from their neighbours) and traffic lights within 25 m. Ways a bike may
  use but a person may not walk join the graph flagged `NO_FOOT`, which walks skip. Junctions
  are kept at the top and bottom of hills (Douglas-Peucker on each way's height profile, 3
  m) so merging stretches doesn't hide a climb.
- **The search**: A* over junctions, cost = seconds x a factor per profile and part (Low
  stress counts a second on a main road as 12, Quieter 3.5, Fastest 1.15), plus a penalty
  for crossing a busy road where there are no lights (60 s, 20 s, none). Speed falls with
  the grade (less with a motor) and rises downhill to a cap. Where riding isn't allowed the
  edge is walked at 1.1 m/s. E-scooters follow each state's rules: footpaths or not, a
  speed per kind of way, and the busiest road allowed. Routes take 1 to 50 ms on a
  computer for 3 to 15 km.
- **Bike and train** (`core/src/bikeplan.rs`): one search from the start to the 30 nearest
  stations within 8 km; ride to the quickest six, park, and plan on from each with the
  ordinary router. On board: a copy of the day's timetable with only what the city lets a
  bike (or scooter) on (`bikes::on_board_at`), the five quickest stations to ride to, the
  ten nearest the end, one scan from each to all of those, then the ride from there. The
  longest ride setting is in range (metres ridden, plus 18 per metre climbed with a motor).
- Bike options are [OptionView]s like any trip, with "bike" legs, so the list, the map
  (coloured by part, walking dashed) and sharing need nothing new. They aren't laid over
  live times or pinned yet.

### Step-free trips

The Step-free chip on the Plan tab, or Settings > Trips > Step-free trips, plans with a
copy of the day's timetable built for it (`BuildOptions::step_free`):

- trips the timetable marks `wheelchair_accessible = 2` are left out;
- stations marked `wheelchair_boarding = 2` (the station's own value, or its platforms' when
  they agree) can't be got on or off at, though trains still run through them
  (`Timetable::blocked`, checked by the router where it boards and alights, and in
  `latest_times`); the trip's own start and end are allowed and said;
- walks take the step-free way (no steps, nothing marked wheelchair=no), or none.

Each option then says plainly what the timetable doesn't know: "Step-free access not known
at …", "Not known if the Tram 86 is step-free", or that the city's timetable has no
step-free data at all. A live alert on the trip about a lift, escalator or ramp (how
Melbourne's lift outages come) is named in the same note. Walking links written by hand
(the Metro Tunnel concourses) and the timetable's own transfers are kept as they are.

### Later improvements

- **Fewest changes as an option**: the router already keeps labels per number of trains,
  so it could also offer "one change, arriving 10 minutes later" next to the fastest.
- **Profile search** ("every trip in the next hour") for a departure-board style list.
- **Live delays in routing** (done): for today, `with_live` builds a copy of
  the timetable with each late trip moved by its delay (never earlier than timetabled,
  never leaving before it arrived at the previous stop) and cancelled trip parts dropped,
  and the router plans on that. Plans made this way don't add the delay a second time.
- **Line filters** ("Cranbourne trains only") and avoided stations.
- Times are stored as seconds after midnight of the service day; GTFS times past 24:00
  are normal and handled.

## Screen

- Four tabs (Rogue's ask, 20 Dec 2026): Explore (1, the map), Plan (0), Pinned (4) and
  Settings (3); the home screen (5) in One home screen. Saved (2) and Ride (6) went into
  Plan. Plan's Train, Ride or Both is `plan_mode` in settings.txt (`PlanMode`, fitted to
  the sections by `Settings::plan_mode_shown`): Train plans with `plan_trains`, Ride and
  Both with `plan_bikes`, Ride keeping only the trips ridden all the way. Saved trips
  (favourites.txt) keep their mode and any spot at an end as three more columns, written
  only when they're needed, so a train trip between stops is the same line as ever; the
  widget and the saved-trip alerts follow only trips by train between stops
  (`Favourite::by_train`).
- Plan tab: Train, Ride or Both, From / To with type-ahead search (stations first, then
  stops) and, when a box is tapped, Here, Home and Work, the last six stations and the last
  four places (`recent::offers`, places in recent_places.txt), the saved trips under the
  boxes, Swap, Leave after or Arrive by, time and date, Plan,
  Earlier trains and Later trains. Results: a comparison table whose rows open the option's
  details in place: a compact timeline (time column, a rail in the mode's colour, stations
  with platforms) where each ride's "N stops" line opens the stops on the way
  (`Timetable::stops_between`). Opened legs are kept by option name in the app, so they stay
  open across the 30-second refresh and live replans. A warning card only when the
  timetable is missing or out of date.
- Arrive by (`Planner::compare_arrive_by`): for each place to change, a binary search on
  the leave time for the latest trip that still arrives in time (the earliest arrival from
  a leave time only grows with it), within four hours before the time asked for.
- Pinned tab: the pinned trip (saved in current_trip.txt with its name and leave time) is
  found again with `Session::trip` once the timetable loads and on new live info, and shown
  with leaves-in or arrives-in, the next step from `session::next_step` (board, get off,
  next stop), the same timeline with the leg being ridden (`session::riding_leg`) opened once
  by itself, live news and a Map button. Live info is
  also fetched every two minutes while a pinned trip is under way today.
- Explore tab (the map): a search box (stops offline, streets and places on tap), Near me, the
  OpenStreetMap street map under the network, and every station, tram stop and bus stop
  as dots that appear by zoom level (at most 500 at once), and train, tram and bus routes as
  light blue, green and red lines (`core/src/routelines.rs`): when each part of the timetable
  is read, each route's shapes are walked in 5 m steps and snapped to points within 15 m made
  by earlier shapes, so routes on the same track or road share points and the bits between
  them; stretches between junctions with the same routes become one line (buses: about
  50,000 lines, 3 MB in the cache). Replacement buses in the train feed are left out. The
  map joins lines that look the same in the chosen style into longer strokes, finds them
  through a 1 km grid and draws a mode's lines only at zooms where its stops show (trains
  always), apart from a tapped stop's routes. Buttons at the map's left hide each mode.
  Tiles are fetched one at a time by a background thread, kept on disk for at least 7 days
  with ETag checks, and a missing tile is drawn from a zoomed part of an ancestor tile.
- Bikes layer: `Streets::bike_paths_in` finds the bike-path edges (kind `KIND_PATH` in the
  bike layer) through the street map's 220 m grid for the screen, once zoomed in as far as
  bus lines show, and the map draws them as one green path under the route lines.
- Settings tab, in groups, each setting one row. Settings holds the timetable (Update now, Import zip,
  weekly update on or off, which kinds of transport to plan with), the app's build and
  update check, the live API key and the planning choices.
- Looks: every colour, and what each tab is called and where it sits, comes from the `Look`
  global in app.slint; `core/src/look.rs` keeps the looks' names (saved in look.txt, never
  renamed or reordered, new ones on the end) and the widgets' colours. The city looks
  (Auckland, Sydney and Queensland style, ids 9 to 11) copy the layout, tab names and
  general palette of AT Mobile, Opal Travel and Translink, never their names, logos or
  artwork. Queensland style prints each live departure against the timetable ("+3"),
  from `LegLive::offset` (`core/src/live.rs`).

## The keyboard and the back button

Android's back button reaches a Slint app as a key, and keys only go to the element with the
focus and the elements around it. So the whole window sits in one FocusScope, `keys` in
app.slint, which handles Back, and a 400 ms timer hands the focus back to it whenever
nothing has it (after a box lets go, or a tab changes). The timer must leave a text box
alone, or the keyboard closes as soon as it opens: it asks Slint's own
`TextInputInterface.text-input-focused` (exposed as AppWindow's `typing`), which Slint keeps
for every TextInput, so a new box needs nothing added. Builds up to 68 kept a list of
flags, one per box, and each box left off the list lost the keyboard (the ATP server's
address in build 67). `rust/ui-test` taps every box in every look to keep it that way.

## Settings and secrets

- No keys in code. The live API key is typed into the app and kept in its private storage
  on the phone only; it is never in the repository, CI or the APK.
- Walking links are in `rust/core/src/links.rs`; the command-line check takes
  `--links my_links.txt` to try others.

## TalkBack

Slint draws every screen itself and its Android backend tells Android nothing about them, so
on its own TalkBack finds nothing to read. `rust/android/src/access.rs` walks Slint's elements
(the app is built with Slint's debug info for this) for the accessible roles and labels in
`app.slint`, and every half second while a screen reader is on sends Android the list when it
has changed. `AccessBridge.java` gives it to TalkBack as virtual views of the window, so
swiping moves between them; a double tap comes back as a tap at the element's middle, and
TalkBack's scroll actions scroll the part of the screen they're in. An overlay that covers the
screen sets `accessible-id: "modal"` so what's under it isn't read, and the map sets
`accessible-id: "map"` so its buttons are read but not what's drawn on it; with TalkBack on,
Here (under a tapped From or To box) plans from where you are without the map. A scrolling part
says which ways it can scroll, so TalkBack scrolls it on as you swipe past its end and moves
on to the tabs once it's at the bottom. Each thing keeps its virtual view id from list to list
(by its kind, label and scrolling part), and every list tells TalkBack the whole window
changed, so it never reads a thing at its place from before a scroll. Coming into a scrolled
part from above (or below), the part scrolls to its top (or end) and the focus goes to its
first (or last) thing. Things are read in app.slint's order, with the tabs last. Symbols in
labels ("⇅", "☆") aren't read. Touching the screen to hear
what's under your finger isn't supported: the app gets its touches straight from Android's
input queue, which TalkBack's hover events don't reach as views. The UI tests check the list
and the actions on the computer (`talkback` in rust/ui-test).
