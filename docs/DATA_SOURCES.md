# Data sources and Metro Tunnel facts

Checked on 11 December 2026 (Melbourne) and 19 December 2026 (ferries, Sydney, Auckland).
Each fact says where it was read. What the app does with each city is in
`rust/core/src/city.rs`.

## Timetable (what the app uses now): GTFS Schedule

- Publisher: Transport Victoria Open Data Portal, dataset "GTFS Schedule".
  https://opendata.transport.vic.gov.au/dataset/gtfs-schedule
- One zip, about 263 MB, covering every mode. Inside, each mode is a numbered folder
  holding its own GTFS zip: 1 regional train, **2 metropolitan train**, **3 tram**, **4 bus**
  (the three the app uses),
  5 regional coach, 6 regional bus, 10 interstate, 11 SkyBus.
- Updated weekly (or as needed); each export covers a rolling 30 days.
- Licence: Creative Commons Attribution 4.0. Attribute "Transport Victoria" in the app's
  About screen.
- The dataset page shows a direct download and does not say an account is needed.
  The download address on the page at the time of writing is the app's (`GTFS_URL` in
  `rust/android/src/lib.rs`).

## Live delays: GTFS Realtime (metro trains, trams and buses)

- Dataset "GTFS Realtime" on the same portal:
  https://opendata.transport.vic.gov.au/dataset/gtfs-realtime
- Metro Train and Yarra Trams have three feeds each: Trip Updates, Vehicle Positions and
  Service Alerts; Metro and Regional Bus has Trip Updates and Vehicle Positions (no
  alerts). Protocol Buffers, GTFS-R standard. Tram and bus ids get the timetable's
  `tram:` and `bus:` in the app. The bus feeds cover the whole state, so the app asks for
  them only while a trip on screen (or the pinned trip) rides a bus; Sydney's and
  Brisbane's bus feeds are handled the same way (`City::bus_trip_updates`).
- Needs an API key from a free portal account (My Account, Profile, API tokens). The
  dataset page names the header `KeyID`; the OpenAPI files name it
  `Ocp-Apim-Subscription-Key`. The app sends both. Limit: each feed's page says 20 to 27
  calls a minute (the dataset page says 24 per 60 seconds); the ATP server holds
  Melbourne to 22 a minute overall.
- Addresses used (from the OpenAPI files):
  `https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/trip-updates`
  `.../metro/service-alerts` and `.../metro/vehicle-positions` (train positions for the
  map; read on a best-effort basis, so a failure there doesn't stop delays showing), the
  same three under `.../tram/`, and `.../bus/trip-updates` and `.../bus/vehicle-positions`
  (from each resource page, 19 Dec 2026; not yet tried with a key).
- Platforms come from the `platform_code` column of `stops.txt`; when it is empty the
  stop name is checked for "Platform N".
- The app matches live trips to timetable trips by GTFS `trip_id`, and stops by
  `stop_id`. That the realtime ids equal the schedule ids is the GTFS-R standard but has
  not been checked against the live feed yet (it needs a key).
- The portal moved API access to its own accounts in 2025; old keys from the previous
  developer portal stopped working on 30 September (portal news item "Consolidating
  Access to Transport APIs").

## Alternative: PTV Timetable API v3

- Request a developer id and key by email (APIKeyRequest@ptv.vic.gov.au, subject
  "PTV Timetable API – request for key"), per PTV's key and signature document on vic.gov.au.
- Each request is signed with HMAC-SHA1 of the path plus `devid`, using the key.
- Good for live departures from one stop, but it is a request-per-question web API, so
  it doesn't suit an offline planner that compares many interchanges. Not used here.

**Recommendation:** GTFS Schedule for the timetable (no key needed), then GTFS Realtime
Trip Updates for delays once the planner works. Both are the official open data.

## Metro Tunnel facts the planner relies on

- Stations, north-west to south-east: Arden, Parkville, State Library, Town Hall, Anzac.
  Opened 30 November 2025; full timetable ("Big Switch") from 1 February 2026.
  Source: Wikipedia "Metro Tunnel" (cached 7 Dec 2026).
- From 1 February 2026 Sunbury, Cranbourne and Pakenham trains run through the tunnel
  and no longer use the City Loop. Craigieburn and Upfield trains run through the City
  Loop. Sources: Wikipedia "Metro Tunnel"; Transport Victoria "More ways to move:
  Craigieburn and Upfield".
- Interchanges between the tunnel and the City Loop, as Transport Victoria describes them:
  - **Melbourne Central to State Library**: underground concourse.
  - **Flinders Street to Town Hall**: Campbell Arcade / Degraves Street subway.
  - "It takes about four minutes to walk across each concourse."
    Source: transport.vic.gov.au, "City Loop and Metro Tunnel stations".
  - **North Melbourne to Arden**: an 8 minute walk. Source: Transport Victoria,
    "More ways to move: Craigieburn and Upfield".
  - You don't need to touch off and on again when changing between Metro Tunnel and City
    Loop stations. Source: Victoria's Big Build FAQ "How will passengers change between
    City Loop and Metro Tunnel services?".
- Other interchanges named by Big Build: Caulfield, Malvern and Footscray.

## What this means for Westall to Upfield

Westall is on the Cranbourne and Pakenham lines, which now run citybound through the
Metro Tunnel. Upfield trains run through the City Loop. So the real choices are:

1. Stay on to **State Library**, walk to **Melbourne Central** (about 4 min), Upfield train.
2. Stay on to **Town Hall**, walk to **Flinders Street** (about 4 min), Upfield train.
3. Stay on to **Arden**, walk to **North Melbourne** (8 min), Upfield train. Upfield
   trains call at North Melbourne after leaving the loop.
4. Get off at **Caulfield**, take a **Frankston** train into the City Loop (Frankston
   trains returned to the loop on 1 February 2026), then change again at a loop station
   (Parliament, Melbourne Central, Flagstaff, Southern Cross or Flinders Street) for an
   Upfield train. Two changes, no walking between stations. Big Build lists Caulfield as
   an interchange for lines that run to the City Loop.

The app works all of these out from the timetable and shows them side by side. Which one
wins changes through the day with the loop direction and how the trains line up.

## Ferries in Melbourne: the Queenscliff to Sorrento ferry

- Transport Victoria's GTFS Schedule has folders 1 to 6, 10 and 11 (regional and metro
  train, tram, bus, coach, interstate, SkyBus). None is a ferry, and the dataset page names
  no ferry (read 19 Dec 2026). The ferry is run by Searoad, not by Transport Victoria.
- Searoad's own timetable page (searoad.com.au) gives a 40 minute crossing and hourly
  sailings, but its timetable widget showed a date in 2023 and no sailings when read, and
  Searoad publishes no GTFS. So the app has no Queenscliff ferry yet; nothing is made up.
- To add it: write a small GTFS zip (stops Queenscliff Harbour and Sorrento Pier, one
  route with route_type 4, trips from Searoad's current timetable) and add it as an extra
  part of Melbourne's timetable, or ask Searoad or Transport Victoria for a feed. Its times
  would need checking against Searoad each season (more sailings in summer).
- The same is true of Port Phillip Ferries (Docklands, Geelong, Portarlington).

## Sydney: Transport for NSW Open Data Hub

- Account and key: opendata.transport.nsw.gov.au, sign up, add an application, copy its
  API key. Every request, the timetable downloads included, sends the header
  `Authorization: apikey <key>`. The default plan allows 5 requests a second and 60,000 a
  day (opendata.transport.nsw.gov.au, "API Basics"). The app waits 250 ms between live
  requests.
- Timetable: the "Timetables For Realtime" bundles, whose ids the realtime feeds use. One
  plain GTFS zip per part, each read with its own id prefix so they can't clash:
  - `v1/gtfs/schedule/sydneytrains` (trains, ids as they are)
  - `v2/gtfs/schedule/metro` (Sydney Metro is on version 2; `train-metro:`)
  - `v1/gtfs/schedule/lightrail/innerwest`, `/cbdandsoutheast`, `/parramatta` (L1, L2 and
    L3, L4; `tram-iw:`, `tram-cse:`, `tram-par:`)
  - `v1/gtfs/schedule/ferries/sydneyferries` (`ferry:`)
  - `v1/gtfs/schedule/buses` (`bus:`, the biggest part)
  all under `https://api.transport.nsw.gov.au/`. Paths from the hub's dataset page and an
  open-source client (nsw-journey-watch), which also says Metro's schedule is v2 and the
  rest v1. Sizes and how often they change were not on the pages read; the app updates
  weekly like Melbourne. A light rail, ferry or bus part that fails to download is left
  out (and logged); the trains and metro must come.
- Live: trip updates `v2/gtfs/realtime/sydneytrains`, `v2/gtfs/realtime/metro`,
  `v2/gtfs/realtime/lightrail/innerwest`, `v1/gtfs/realtime/lightrail/cbdandsoutheast` and
  `/parramatta`, `v1/gtfs/realtime/ferries/sydneyferries`; alerts
  `v2/gtfs/alerts/{sydneytrains,metro,lightrail,ferries}`; positions
  `v2/gtfs/vehiclepos/{sydneytrains,metro,lightrail/innerwest}` and
  `v1/gtfs/vehiclepos/{lightrail/cbdandsoutheast,lightrail/parramatta,ferries/sydneyferries}`.
  The ids in each feed get the same prefix as its timetable part. Buses are left out of
  live info: their feed covers all of Sydney and is many megabytes.
- Not checked yet: none of these addresses could be reached from the machine the app was
  built on, so the paths for the v2 light rail, alerts and positions feeds, and whether
  each feed's ids match its bundle, are still to be seen on a phone with a key.

## Auckland: Auckland Transport

- Timetable: `https://gtfs.at.govt.nz/gtfs.zip` (Mobility Database lists it with no
  sign-in), one plain GTFS zip for trains, buses and ferries; each route's `route_type`
  says which (2 train, 3 and 7xx bus, 4 ferry).
- Live: `https://api.at.govt.nz/realtime/legacy/tripupdates`, `/servicealerts` and
  `/vehiclelocations` (Mobility Database), with the key from dev-portal.at.govt.nz (sign
  up, subscribe to the realtime product) in `Ocp-Apim-Subscription-Key`. The feeds answer in
  JSON unless asked for `Accept: application/x-protobuf`, which the app sends. Limits: 600
  calls a minute and 35,000 a week, and the feed updates every 30 s, so the app asks for
  positions at most every 30 s (every 60 s while you ride).
- Not checked yet on the real feeds.

## Brisbane and South East Queensland: Translink

- Timetable: `https://gtfsrt.api.translink.com.au/GTFS/SEQ_GTFS.zip` (data.qld.gov.au's
  resource page; cached copy about 37 MB), one zip for trains, the Gold Coast light rail,
  buses and ferries. Licence CC BY 4.0.
- Live: no key ("Authentication is not required", translink.com.au GTFS-RT page). The app
  reads `.../api/realtime/SEQ/TripUpdates/{Rail,Tram,Ferry}`,
  `.../SEQ/VehiclePositions/{Rail,Tram,Ferry}` and `.../SEQ/alerts` under
  `https://gtfsrt.api.translink.com.au`; buses are left out like Sydney's. Cairns has its
  own feeds (`.../realtime/CNS/...`) and timetable, not added yet; other Queensland towns
  have timetables only.

## Adelaide: Adelaide Metro

- Timetable: `https://gtfs.adelaidemetro.com.au/v1/static/latest/google_transit.zip`
  (Data SA says it updates daily). Licence CC BY 4.0; credit "Adelaide Metro, Department for
  Infrastructure and Transport, South Australia".
- Live: `https://gtfs.adelaidemetro.com.au/v1/realtime/{trip_updates,service_alerts,vehicle_positions}`,
  no key listed. Trip updates refresh every 60 s, positions every 15 s (adelaidemetro.com.au
  developer page). Addresses from an open-source client (ha-adelaide-metro), not yet seen
  on the agency's own page.

## Perth: Public Transport Authority of WA

- Timetable: `https://www.transperth.wa.gov.au/TimetablePDFs/GoogleTransit/Production/google_transit.zip`
  (the Spatial Data Access page's link, which agrees to the PTA's licence). The licence
  allows using and passing on the data if we say it is free of charge from
  www.transperth.wa.gov.au, and bars using PTA marks (such as the Transperth name) with it.
- Live: none published.

## Canberra: Transport Canberra (light rail only)

- Current timetable: `https://transport.api.act.gov.au/gtfs/data/gtfs/v2/google_transit.zip`,
  HTTP Basic sign-in with a client id and secret from Transport Canberra's Anypoint portal
  (MyWay+ GTFS developer access guide v1.2). Rogue found that access asks for a business
  with employees, so we can't use it. Licence CC BY 4.0.
- Open downloads still on transport.act.gov.au, checked 19 Dec 2026 on Mobility Database:
  - buses and light rail, `/googletransit/google_transit.zip` (mdb-936): last fetched
    10 Apr 2025, services 27 Mar to 4 Jul 2025, so out of date;
  - light rail only, `/googletransit/google_transit_lr.zip` (mdb-935, Canberra Metro,
    CC BY 4.0): fetched 10 Feb 2026, services to 31 Dec 2026.
  Neither covers Canberra's buses today. At Rogue's pick (19 Dec 2026) the app has Canberra
  with the light rail zip alone, as "Canberra (light rail only)", credited to Transport
  Canberra and Canberra Metro (CC BY 4.0). Its services end 31 Dec 2026; if no newer zip
  appears there, the timetable runs out and the app says so.
- Live: the guide names only the host, not the GTFS-R paths.

## Hobart and Tasmania

- Timetable: `https://www.transport.tas.gov.au/__data/assets/file/0011/557615/tas_gtfs.zip`,
  one zip for the whole state (Metro Tasmania and the others), "refreshed periodically".
  Licence CC BY 4.0.
- Live: none published.

## Cities' clocks

Timetables are in each city's local time. Melbourne and Sydney: UTC+10, summer time (+11)
from 2:00 on the first Sunday in October to 3:00 on the first Sunday in April. Auckland:
UTC+12, summer time (+13) from 2:00 on the last Sunday in September to 3:00 on the first
Sunday in April. Canberra and Hobart keep Sydney's time. Brisbane UTC+10 and Perth UTC+8,
all year. Adelaide UTC+9:30, summer time (+10:30) on Melbourne's dates. Written out in
`rust/core/src/tz.rs`, so the app plans by the city's clock
whatever zone the phone is in.

## New app builds

- GitHub's REST API, no account: `https://api.github.com/repos/RoguePilot-claude/Australian-Transport-Planner/releases?per_page=30`.
  Unauthenticated calls are limited to 60 an hour per address; the app asks at most about
  once a day. Only links on github.com (and GitHub's download host) are opened.

## Things not yet confirmed

- Checked against the 4 Dec 2026 feed: `transfers.txt` in the metro train zip has only
  in-seat links (`transfer_type` 4, Metro Tunnel trains carrying on as another line at
  Town Hall), no walks. The walks come from `rust/core/src/links.rs`.
- The metro zip also has "Replacement Bus" routes (route type 400 like the trains);
  the planner names them after their line, for example "Upfield replacement bus".
- Exact GTFS station names (the app matches loosely, for example "Flinders Street"
  matches "Flinders Street Railway Station"). The desktop check in the README prints a
  warning if a walking link's station isn't found.
- How the Upfield line's loop direction changes through the day; the timetable data
  decides this, nothing is hard-coded.
