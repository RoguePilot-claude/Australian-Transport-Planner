# ATP's own feed server (atp-feeds)

19 December 2026 (Lin).

**The server is the Cloudflare Worker at `https://atp-feeds.rogue-api.workers.dev`**
(deployed 19 Dec from main, free plan). It is the only ATP server, and the app uses it by
default, with no address to type. People can add **their own key** in Settings: the app
then asks the agency directly and uses the server only if the agency doesn't answer. Big open timetable zips go straight from each agency.

The Rust server in `rust/feeds/src/` is **kept as an optional self-host** (for a VPS, or if
we ever leave Cloudflare), but it is **not deployed anywhere**. It ran on Rogue's PC behind
a Cloudflare quick tunnel for part of 19 Dec, then Rogue scrapped home hosting. Both
servers pass the same local test (`rust/feeds/test/e2e.py`, fake agency, fake keys):

- `rust/feeds/worker/`: the Cloudflare Worker and its Durable Object (TypeScript). Live.
- `rust/feeds/src/`: the same server in Rust. Optional, not deployed.

They serve the same paths and follow the same rules, so the app can't tell them apart.
**Keys and deploying: see "Deploying" at the end.**

## Why

Today each person pastes their own free key per city into Settings, and each phone asks the
agency. A published app can't ship our keys in the APK, and can't ask every buyer to get
keys. So we run one small server that holds the keys, fetches each city's live feeds itself,
and hands the same cached bytes to every phone. The agency sees one client however many
people use the app: our calls to them do not grow with users, only our bandwidth does.

## What the app calls

Nothing new on the phone side. Every timetable and live request already goes through
`City::fetch_url` and `City::headers` (`rust/core/src/city.rs`). With
`city::PROXY = Access::Proxy("https://<server>")` a request for an agency address becomes
`<server>/<city id>/<agency host>/<path>`, with no key. So the server answers exactly:

| City | Live (GTFS-R, protobuf) | Timetable zips |
|---|---|---|
| melbourne | 3: `api.opendata.transport.vic.gov.au/.../v1/metro/{trip-updates,service-alerts,vehicle-positions}` | 1: the 263 MB `gtfs.zip` |
| sydney | 16: 6 trip updates, 4 alerts, 6 positions under `api.transport.nsw.gov.au/v1|v2/gtfs/...` | 7 bundles under `.../gtfs/schedule/...` |
| auckland | 3: `api.at.govt.nz/realtime/legacy/{tripupdates,servicealerts,vehiclelocations}` | 1: `gtfs.at.govt.nz/gtfs.zip` |

The server builds this list at start from the core crate (`trip_updates()`, `alerts()`,
`positions()`, `source()`), the same functions the app uses, so a feed added to `city.rs`
is served by the next server build with no second list to keep in step. Any other path is
a 404 and only GET and HEAD are answered: it is **not an open proxy**, so nobody can use it
to reach other places with our keys. Headers from phones are never passed on.

Two more paths: `/healthz` (public, "ok") and `/status` (JSON for us: every feed's age, size,
polls, failures, phones served, 304s, and each agency's calls this minute and today). Status
listens on a second address, `127.0.0.1:8788`, which is never published.

`atp-feeds --routes` prints all 31 paths as JSON (city, kind, our path, agency address,
whether the key is needed), straight from the core crate. The Worker ships that file, so it
gets the same allowlist without a hand-kept copy.

## The server: a Cloudflare Worker

Cloudflare's limits below were read from developers.cloudflare.com on 19 Dec 2026 (pages
dated 13 Nov to 17 Dec 2026).

### Shape

```
phone ──> Worker (any Cloudflare data centre) ──> one Durable Object "feeds" (Oceania) ──> agency
          checks the path,                         holds every city's cached feeds,
          302s open timetable zips,                the per-agency budget, and the keys'
          streams Sydney's keyed zips              use; fetches only when a feed is due
```

- **Why a Durable Object and not only the cache.** Cloudflare's Cache API is per data centre:
  "the contents of the cache do not replicate outside of the originating data center". Phones
  across Australia and New Zealand land on several centres, each missing on its own, so the
  agency would get one fetch per centre per interval. Transport Victoria allows 24 calls a
  minute per key and our schedule already uses 11, so two centres would break it. A
  Durable Object is one instance that "does not currently change locations after [it is]
  created", so every phone's request meets the same cache and the same budget. It's
  created with the location hint `oc` (Oceania), close to the agencies.
- **One object for all three cities, not one each.** The free plan gives 13,000 GB-s of
  Durable Object time a day, and an object is billed at 128 MB while it's active. One object
  busy all day is 86,400 s × 0.125 GB = 10,800 GB-s, under the limit; three would be 32,400.
- **Fetch when asked, no timer.** Cron Triggers can't go below a minute, and an alarm every
  15 s would keep the object awake (and billed) all day even with no phones. Instead the
  object does what the Rust server does: a phone asks, and if the feed is older than its
  interval and the budget allows, one fetch goes to the agency while other phones wait for
  it. Nobody asking means no calls and no billed time.
- **The same rules as the Rust server:** intervals, per-minute, gap and daily budget with the
  same numbers, back-off after failures, refusing answers that aren't GTFS-R (here only the
  first-byte check, to stay inside the CPU limit), 503 when older than 5 minutes, ETag and 304.
  Today's call counts are saved in the object's own storage once a minute (1,440 rows a day,
  against 100,000 free).
- **Passthrough only.** The Worker never decodes a feed. Free Workers get 10 ms of CPU per
  request, but "waiting on network requests ... does not count", so passing bytes through
  is safe.

### Free plan against our load

| Limit (free plan) | Ours | Fits? |
|---|---|---|
| 100,000 Worker requests a day (reset 00:00 UTC) | one per phone request | **Tightest.** See below |
| 100,000 Durable Object requests a day | one per phone request | Same as above |
| 13,000 GB-s of Durable Object time a day | at most 10,800 with one object | Yes, only with one object |
| 10 ms CPU per request | passthrough, no decoding | Yes |
| 50 subrequests per request | 1 or 2 | Yes |
| 128 MB memory | the cached feeds (Sydney buses are left out) | Yes |
| Response size: "no enforced limit" | Sydney zips streamed | Yes, but see timetables |
| KV: 1,000 writes a day | — | Not usable for live caching (one write every 86 s) |
| Cron: shortest example is every minute | — | Can't drive 15 s polling; not needed |

Agency calls don't depend on the number of phones (the object's budget sets them), so the
agencies' limits fit exactly as in the table under "Live feeds". **Cloudflare's request
count is what grows with users.** From the app's own timings, an hour with the app open on
the map is about:

| City | Feeds | Phone requests an hour | + a train tapped |
|---|---|---|---|
| Melbourne | 2 every 120 s, positions every 20 s | 240 | +1,200 (every 3 s) |
| Sydney | 10 every 120 s, 6 positions every 30 s | 1,020 | +2,160 (6 every 10 s) |
| Auckland | 2 every 120 s, positions every 60 s | 120 | +120 |

So 100,000 a day is roughly 400 Melbourne or 100 Sydney map-hours a day, before widgets.
That covers testing and a small launch but not a selling app. Over the limit Cloudflare
answers Error 1027 until 00:00 UTC (10 or 11 am in Melbourne and Sydney); the app then
falls back to the person's own key if they have one, or shows no live info.

Three ways to stretch it, smallest first:
1. In server mode the app reads `Cache-Control: max-age` and doesn't ask again before it.
   Melbourne's 3 s tapped-train polling becomes 10 s: 1,200 becomes 360.
2. A bundle path per city and kind (`/sydney/_bundle/positions`): one request returns all
   six feeds, framed so the app can still give each its prefix. Sydney drops from 1,020 to
   about 180 an hour. Needs an app change.
3. Workers Paid, US$5 a month: 10 million requests a month included, then US$0.30 a million,
   no daily cap. The obvious step before selling.

### Timetables through the Worker

- **Melbourne and Auckland:** the Worker answers 302 to the agency (ureq follows it). The
  263 MB zip never passes through Cloudflare.
- **Sydney** (needs the key): the Worker fetches the bundle from Transport for NSW with the
  key and streams the body straight to the phone, passing `Range` on. Response size has no
  enforced limit and waiting on the network isn't CPU time, so this fits the free plan.
  Each phone's weekly update costs 7 NSW calls (a thousand Sydney users is about 1,000 a
  day, against 60,000).
  - Not yet known: the bundles' sizes (buses is the big one) and whether NSW honours `Range`.
  - If NSW turns out slow or strict, mirror into **R2** instead: a daily Cron Trigger copies
    the 7 bundles into a bucket and phones download from there. R2's free tier is 10 GB
    stored, 1 million writes and 10 million reads a month, with **no egress charge**; one
    upload can be up to 5 GiB. Whether a Worker can stream a body of unknown length into R2
    is not confirmed (it may need NSW's `Content-Length`). Note that the Cache API's 512 MB
    object limit applies only if we cache, which this design doesn't.

### Keys and safety

- Keys are Worker **secrets** (`wrangler secret put MELBOURNE_KEY`, and the same for Sydney
  and Auckland): encrypted at Cloudflare, never in `wrangler.toml` or git. For `wrangler dev`
  they go in `.dev.vars`, which is gitignored.
- Only the 31 paths in `routes.json`, GET and HEAD only, no phone headers passed on. Errors
  never echo the agency's response headers or our request headers.
- Cloudflare stands in front, so floods don't reach anything of ours. The real risk is
  someone burning the 100,000 free requests, which turns live info off for everyone until
  00:00 UTC (on the paid plan it costs money instead, so set a usage alert). Cheap guards:
  - The app sends an `X-ATP-Client: <build>` header and the Worker refuses requests
    without it. This keeps out casual use, not a determined copier.
  - A per-address limit in the Worker, by `CF-Connecting-IP`, counted in the isolate's
    memory (rough, but costs nothing). Cloudflare's own rate-limit rules need a domain on
    Cloudflare; not checked for the free plan.
- `/status` is answered only with a secret token header, so it's never public.
- Sydney's timetable streams go straight from the Worker to NSW with our key, so each is
  counted in the hub first: at most 1,000 a day (`timetablesPerDay`, part of the daily
  budget) and 60 an hour from one address. A phone uses about 7 a week.
- **Uptime:** Workers run across Cloudflare's network. A Durable Object restart only loses
  the cache, which refills on the next request.

### The address

The app's server address is `https://atp-feeds.rogue-api.workers.dev`, built in
(`city::DEFAULT_SERVER`; Settings no longer has an address box). Before launch, a domain of Rogue's on Cloudflare would give a
name that doesn't depend on the account (say `atp.<domain>`), routed to the same Worker. A
custom domain also makes the Cache API usable as an optional edge layer, which
`workers.dev` may not be. There is no second server to fail over to: when the Worker
doesn't answer, the app uses the person's own key if they have one.

## Live feeds: polling and caching (Worker and self-host)

The Worker's Durable Object follows these rules too; the numbers are the Rust server's
`feeds.example.toml`, and the Worker uses the same ones.

- **Only while asked.** A feed is fetched only if a phone asked for it in the last 10
  minutes (`idle_after_secs`). The first phone after a quiet spell waits for one fresh
  fetch (up to 10 s); everyone after gets the cache. At 3 am nothing is fetched at all.
- **One fetch per feed at a time.** If ten phones and the poller want the same feed at
  once, one request goes to the agency.
- **Per-agency budget** (`budget.rs`): a 60 s window with our own ceiling below the agency's,
  a least gap between calls (Sydney 250 ms, as its 5 a second needs), and a daily allowance.
  When today's calls run ahead of the clock (more than the day's share so far plus 5%),
  every interval in that city is stretched, up to 8 times, until the clock catches up.
  Calls today are saved each minute and on stop, so a restart doesn't forget them.
- **Failures back off.** A failed fetch is retried after the feed's interval, then double,
  up to 10 minutes. (Found in testing: without this a broken feed was retried every second.)
- **Checked before it's kept.** An answer replaces the cache only if it is a GTFS-R feed:
  it must start like one and read with the app's own `live::read_feed`. An agency's HTML
  error page or a JSON answer (Auckland asked wrongly) is refused and the old data stays.
- **Not served when old.** Older than `max_stale_secs` (5 min), or for a feed paced slower
  than that, a minute past its due time: 503 with `Retry-After`, so the app shows no live
  info rather than old delays as if current.

Intervals in the example config, and the worst case if every feed is wanted all day:

| City | Agency limit | Trips / positions / alerts | Calls, all warm | Share |
|---|---|---|---|---|
| Melbourne | 24 a minute | 15 s / 10 s / 60 s | 11 a minute | 46% |
| Sydney | 5 a second, 60,000 a day | 30 s / 20 s / 120 s (16 feeds) | 46,080 a day | 77% |
| Auckland | 600 a minute, 35,000 a week | 40 s / 30 s / 300 s | 5,328 a day, paced to 4,571 | 91% of the week |

Auckland is the tight one. It may offer one combined feed (trip updates and positions
together) at `realtime/legacy`; if so that halves its calls. To check with a key.

The app asks for positions every 3 s while a train is tapped (Melbourne). Through the server
those are cache hits, fresh every 10 s; harmless, but the app could slow down to the
`Cache-Control: max-age` the server sends.

## Protobuf passthrough (Worker and self-host)

The server never decodes and re-encodes: phones get the agency's own bytes, so the app's
reader, id prefixes and tests stay exactly as they are. Each answer carries
`Content-Type: application/x-protobuf`, an `ETag` (a hash of the bytes),
`Cache-Control: public, max-age=<seconds to the next poll>`, `X-Feed-Age` and, when the feed
has one, `X-Feed-Timestamp` (the header's own time). A phone that sends `If-None-Match`
with the last ETag gets a bodyless 304 when nothing changed.

Not done yet: gzip. The phone's ureq is built without its `gzip` feature, so compressing
would gain nothing today. Turning it on in the app, and keeping one gzipped copy per poll on
the server, should shrink feeds several times.

## Timetable zips (self-host)

The Worker's way is under "Timetables through the Worker" above.

- **Open downloads (Melbourne, Auckland): redirect.** The server answers 302 to the agency's
  address and the phone downloads from the agency (ureq follows redirects). The 263 MB
  Melbourne zip never touches our upload.
- **Keyed downloads (Sydney): mirror.** The server checks each bundle once a day with
  `If-None-Match` / `If-Modified-Since`, downloads a new one to a side file, opens it as a zip,
  keeps the previous copy as `.zip.prev` and swaps the new one in. Phones get it with range
  support (a broken download can resume). The server refuses to start if a keyed city is
  set to redirect, since that would need the key on the phone.
- Sydney's bundle sizes are unknown until we have a key; buses will be the big one. That
  is the server's main bandwidth cost.

## Keys out of git (self-host)

- Keys live in one env file outside the repo, `~/.config/atp-feeds/keys.env`, mode 600
  (the server warns if anyone else can read it): `MELBOURNE_KEY=`, `SYDNEY_KEY=`,
  `AUCKLAND_KEY=`. An environment variable of the same name wins, for a service manager.
  `keys.env.example` in `rust/feeds` has the names and no values; `keys.env` and
  `*.local.toml` are in `rust/feeds/.gitignore`.
- Keys are only put into the agency request headers, built by the app's own
  `City::live_headers`. Error messages drop the URL and never include headers; nothing logs
  a key. A city without a key starts anyway and its feeds answer 503.
- The real settings file goes in `~/.config/atp-feeds/feeds.toml`, also outside git.

## Optional: self-hosting the Rust server

**Not deployed.** The Rust server in `rust/feeds/src` is one binary, a few MB of memory,
idle almost all the time. It serves the same paths with the same rules, and keeps its own
copy of keyed timetable zips, so it doesn't depend on Cloudflare's quotas. It's kept in case
the app moves off Cloudflare (a small VPS in Sydney would be the place), not for a home PC.

History: on 19 Dec it ran on Rogue's PC as two user services (`atp-feeds`, and
`atp-tunnel`, a Cloudflare quick tunnel) and served live feeds from outside, then Rogue
scrapped home hosting the same day. Everything was removed from the PC; its keys file had
never held a key. The unit files `rust/feeds/atp-feeds.service` and
`rust/feeds/atp-tunnel.service` stay as examples.

If it's ever run again:

1. **Service:** `atp-feeds.service` as a user service (no root): two cores, nice 10,
   512 MB cap, restart on failure. Keys in `~/.config/atp-feeds/keys.env`, mode 600, read
   at start, so restart it after changing them.
2. **Reachable without open ports:** a Cloudflare Tunnel (`cloudflared`) only connects
   outwards, so no router port opens and the server's address stays hidden. A quick tunnel
   (`trycloudflare.com`) changes address on every restart, so it's for tests only. A lasting
   one needs a domain on Cloudflare: `cloudflared tunnel login`, `cloudflared tunnel create
   atp`, route `atp.<domain>` to it, and run `tunnel run atp`. Carry only the phone port;
   `/status` stays on its own loopback port.
3. **Safety from outside:**
   - The same path allowlist, GET only, phone headers dropped.
   - Agency calls are set by the budget whatever the traffic.
   - A per-address limit (`per_ip_per_minute`, 300) by `CF-Connecting-IP`, since behind a
     tunnel every request comes from loopback.
   - The `X-ATP-Client` check is still Worker-only.

## Still to do

On the servers:

- gzip: one gzipped copy per poll, sent to phones that ask for it.
- An `X-ATP-Client` check in the self-host server, if it's ever used (the Worker has it as
  `REQUIRE_CLIENT`, off until the app sends the header).
- Try every path with real keys: the Sydney v2 light rail, alerts and positions paths, and
  whether Auckland's combined feed exists, are still unconfirmed (see DATA_SOURCES.md).
  Also Sydney's bundle sizes and whether NSW honours `Range`.

In the app (main has the built-in server address, `live_on()`, and uses the person's own key
first when they've added one):

- Honour `Cache-Control: max-age` in server mode, at least for the 3 s tapped-train
  positions in Melbourne. This is the biggest saving on the free plan.
- Send `X-ATP-Client`, send `If-None-Match` for live feeds (as `tiles_store.rs` already does
  for map tiles), and turn on ureq's `gzip` feature.
- Maybe later: bundle paths (one request per city and kind).

Before selling:
- Each agency's terms for commercial use and passing data on. Victoria's is CC BY 4.0
  (credit "Transport Victoria"); Transport for NSW's and Auckland Transport's terms for a
  paid app aren't checked yet.
- Workers Paid (US$5 a month) with a usage alert.

## Testing locally (Worker and self-host)

```sh
cd rust/feeds
cargo test                       # budget, feed check, routes, and that worker/src/routes.json is current
python3 test/fake_agency.py &    # a stand-in agency on 127.0.0.1:9790 (its calls at /_calls)

# Fake keys for both: MELBOURNE_KEY=fake-vic, SYDNEY_KEY=fake-nsw, and none for Auckland
# (its feeds must answer 503).

# Self-host server: feeds.example.toml with upstream_override = "http://127.0.0.1:9790",
# ports 8797/8798 and a test keys file
cargo run -- my-test.local.toml &
test/e2e.py http://127.0.0.1:8797 http://127.0.0.1:8798/status

# Worker: worker/.dev.vars (gitignored) holds the fake keys, STATUS_TOKEN=test-token and
# UPSTREAM_OVERRIDE=http://127.0.0.1:9790, one per line
cd worker && npm ci && npx wrangler dev --ip 127.0.0.1 --port 8790 &
../test/e2e.py http://127.0.0.1:8790 http://127.0.0.1:8790/status test-token
```

`e2e.py` reads the 46 routes from `worker/src/routes.json` and checks every city. It asks
the fake agency what it received, so it checks the headers too: Melbourne's two key headers,
Sydney's `apikey`, and no key at all for Brisbane and Adelaide. Canberra's light rail
timetable is open, so it's checked as a redirect.

Results on 19 Dec 2026, on main 60813d8 (45 routes): the self-host server passes 32
checks and the Worker 33 (it has the extra status-token check). Canberra's 3 checks are
skipped while it's left out of the app. With Canberra's light rail back (46 routes) the
self-host server passes 33. On the Worker, 50 phones asking at once for one
feed made 1 agency call, and a feed answering HTML was tried 2 times in 35 s, not 35. The
deployed Worker answered a real Brisbane feed (open, 89 KB) on 19 Dec.

When `city.rs` gains or changes a feed, redo the Worker's list
(`cargo run -- --routes > worker/src/routes.json`); `cargo test` fails until it is.

## Deploying

### Keys: the secret names

| Name | What | Where Rogue gets it |
|---|---|---|
| `MELBOURNE_KEY` | Transport Victoria API key | opendata.transport.vic.gov.au: sign in, My Account, Profile, API tokens |
| `SYDNEY_KEY` | Transport for NSW API key | opendata.transport.nsw.gov.au: sign in, add an application, copy its API key |
| `AUCKLAND_KEY` | Auckland Transport subscription key | dev-portal.at.govt.nz: sign up, subscribe to the realtime product, copy the key |
| `STATUS_TOKEN` | Any long random text, for `/status` | make one: `openssl rand -hex 24` |

Brisbane (Translink) and Adelaide (Adelaide Metro) feeds are open, so they need no secret;
their routes have `"key": false` and the server fetches them without one. Perth and Hobart
are timetables only (open zips, redirected), and so is Canberra, which has its open light
rail timetable only (its full timetable needs developer access that Transport Canberra
gives to businesses), so no `CANBERRA_KEY` is needed.

The bare key goes in, with nothing in front of it: no `apikey` (the server adds that for
Sydney). A city without its key still works for the others; its live feeds answer 503 and
the app falls back to the person's own key.

**Keys never go in chat, in git or in `wrangler.toml`.** Rogue adds them as Worker secrets:

**In the Cloudflare dashboard:**
1. dash.cloudflare.com, then Workers & Pages, then `atp-feeds`.
2. Settings, then Variables and Secrets, then Add.
3. Type: **Secret**. Name: `MELBOURNE_KEY`. Value: the key. Save (or Deploy).
4. Same for `SYDNEY_KEY`, `AUCKLAND_KEY` and `STATUS_TOKEN`.

The Worker picks secrets up straight away; nothing else to redeploy. Alternatively, in a
terminal in `rust/feeds/worker`: `npx wrangler secret put SYDNEY_KEY`, which asks for the
value without showing it.

(Only for the optional self-host server: the same first three names go in
`~/.config/atp-feeds/keys.env`, one `NAME=value` a line, mode 600.)

### The Worker (for whoever deploys)

Deployed on 19 Dec at `https://atp-feeds.rogue-api.workers.dev` (account subdomain
`rogue-api`). To deploy again, from an up-to-date main:

```sh
cd rust/feeds/worker
npm ci
npx wrangler login        # Rogue's Cloudflare account
npx wrangler deploy       # creates the Worker and its Durable Object (first deploy runs migration v1)
```

1. Deploy prints the address: `https://atp-feeds.<account subdomain>.workers.dev`.
2. Rogue adds the secrets (above).
3. Check it: `curl https://atp-feeds.<…>.workers.dev/healthz` should answer `ok`, then
   `curl -H "Authorization: Bearer <STATUS_TOKEN>" https://atp-feeds.<…>.workers.dev/status`.
4. The app uses that address by default (Settings can change it).
5. Watch the Workers request count in the dashboard for the first days (free plan: 100,000
   a day).

Nothing in `wrangler.toml` is secret. `REQUIRE_CLIENT` is `"0"` until the app sends
`X-ATP-Client`. `PER_IP_PER_MINUTE` is 300.

### Getting a domain (Rogue asked how to get a free one)

- **For now none is needed.** The Worker's `workers.dev` address is free and is what the
  app will use.
- **Cloudflare doesn't give domains away.** It sells them at cost through Cloudflare
  Registrar (no markup). A `.com` is roughly US$10 to 11 a year, but check the current
  price there. It is then on Cloudflare already, ready for `atp.<domain>` to point at the
  Worker.
- **Truly free domains:** the old Freenom free domains are gone. A few free subdomain
  services can be added to Cloudflare (eu.org, for one, though approval can take weeks).
  They're fine for tinkering but not for an app that's being sold: the service can
  withdraw the name.
- **The suggestion:** stay on `workers.dev` while testing, and buy a cheap domain through
  Cloudflare before launch, once the app has its final name.

## Running the self-host server

Not deployed; for a VPS or a test.


```sh
cd rust/feeds
cargo test                                   # budget, feed check, routes
cargo build --release
mkdir -p ~/.config/atp-feeds && cp feeds.example.toml ~/.config/atp-feeds/feeds.toml
cp keys.env.example ~/.config/atp-feeds/keys.env && chmod 600 ~/.config/atp-feeds/keys.env
target/release/atp-feeds ~/.config/atp-feeds/feeds.toml
curl -s 127.0.0.1:8788/status
```

`rust/feeds` is its own Cargo workspace (it depends on `../core` by path), so the app's
build and `Cargo.lock` are unchanged.
