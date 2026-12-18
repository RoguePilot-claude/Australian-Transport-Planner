# Data sources and Metro Tunnel facts

Checked on 11 December 2026. Each fact says where it was read.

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

## Live delays: GTFS Realtime (metro trains only)

- Dataset "GTFS Realtime" on the same portal:
  https://opendata.transport.vic.gov.au/dataset/gtfs-realtime
- Metro Train has three feeds: Trip Updates, Vehicle Positions and Service Alerts.
  Protocol Buffers, GTFS-R standard.
- Needs an API key from a free portal account (My Account, Profile, API tokens). The
  dataset page names the header `KeyID`; the OpenAPI files name it
  `Ocp-Apim-Subscription-Key`. The app sends both. Limit: 24 calls per 60 seconds.
- Addresses used (from the OpenAPI files):
  `https://api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/trip-updates`
  `.../metro/service-alerts` and `.../metro/vehicle-positions` (train positions for the
  map; read on a best-effort basis, so a failure there doesn't stop delays showing).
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

## New app builds

- GitHub's REST API, no account: `https://api.github.com/repos/RoguePilot-claude/Melbourne-train-planner/releases?per_page=30`.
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
