#!/usr/bin/env python3
"""Probes a running atp-feeds (home server or Worker) that talks to test/fake_agency.py.

Usage: test/e2e.py <base URL> <status URL> [status bearer token]
The fake agency must run on 127.0.0.1:9790 (FAKE=... to change), with fake keys for
Melbourne and Sydney (and Canberra as id:secret, when it's in the app) and none for Auckland.
A city or kind that isn't in routes.json is skipped.
"""
import json, os, sys, time, urllib.error, urllib.request

base, status_url = sys.argv[1], sys.argv[2]
token = sys.argv[3] if len(sys.argv) > 3 else None
fake = os.environ.get("FAKE", "http://127.0.0.1:9790")
here = os.path.dirname(os.path.abspath(__file__))
routes = json.load(open(os.path.join(here, "..", "worker", "src", "routes.json")))


def route(city, kind, contains=""):
    return next((r["route"] for r in routes if r["city"] == city and r["kind"] == kind and contains in r["route"]), None)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def get(path, method="GET", headers=None, full=False):
    url = path if path.startswith("http") else base + path
    req = urllib.request.Request(url, method=method, headers=headers or {})
    try:
        with opener.open(req, timeout=30) as r:
            return (r.status, dict(r.headers), r.read()) if full else r.status
    except urllib.error.HTTPError as e:
        return (e.code, dict(e.headers), e.read()) if full else e.code


def agency_calls(path_part):
    with urllib.request.urlopen(fake + "/_calls", timeout=10) as r:
        return [c for c in json.load(r) if path_part in c["path"]]


passed = failed = 0


def want(got, expected, what):
    global passed, failed
    if got == expected:
        passed += 1
        print(f"ok   {what}")
    else:
        failed += 1
        print(f"FAIL {what} (got {got!r}, want {expected!r})")


vic = route("melbourne", "trips")
code, h, _ = get(vic, full=True)
want(code, 200, "melbourne live feed, first ask")
want(h.get("Content-Type", h.get("content-type")), "application/x-protobuf", "protobuf content type")
etag = h.get("ETag") or h.get("etag")
want(get(vic, headers={"If-None-Match": etag}), 304, "same feed again with its ETag")
want(agency_calls(vic.split("/", 2)[2])[-1]["keys"], {"keyid": "<set>", "ocp-apim-subscription-key": "<set>"}, "melbourne sends both key headers")
want(get(route("sydney", "trips", "ferries")), 503, "agency HTML refused (sydney ferries)")
syd = route("sydney", "positions", "sydneytrains")
want(get(syd), 200, "sydney live feed")
want(agency_calls(syd.split("/", 2)[2])[-1]["keys"], {"authorization": "apikey <set>"}, "sydney sends apikey")
want(get(route("auckland", "trips")), 503, "auckland without a key")

for city in ("brisbane", "adelaide"):
    for kind in ("trips", "positions", "alerts"):
        p = route(city, kind)
        want(get(p), 200, f"{city} {kind}, open feed, no key set")
        want(agency_calls(p.split("/", 2)[2])[-1]["keys"], {}, f"{city} {kind} sends no key")

can = route("canberra", "timetable")
if can:
    # The self-host server mirrors at start; give it a moment.
    for _ in range(10):
        if get(can) == 200:
            break
        time.sleep(1)
    want(get(can), 200, "canberra keyed timetable")
    want(get(can, headers={"Range": "bytes=0-9"}), 206, "canberra timetable, a range")
    want(agency_calls(can.split("/", 2)[2])[-1]["keys"], {"authorization": "Basic <id:secret>"}, "canberra signs in with Basic id:secret")
else:
    print("skip canberra (not in the app)")
want(get(route("sydney", "timetable", "sydneytrains"), headers={"Range": "bytes=0-9"}), 206, "sydney keyed timetable, a range")
want(get(route("sydney", "timetable", "buses")), 200, "sydney keyed timetable, whole")

for city in ("melbourne", "auckland", "brisbane", "adelaide", "perth", "hobart"):
    if route(city, "timetable"):
        want(get(route(city, "timetable")), 302, f"{city} open timetable redirected")

want(get("/sydney/evil.example.com/steal"), 404, "unknown path")
want(get(vic, method="POST"), 405, "POST refused")
if token:
    want(get(status_url), 404, "status hidden without the token")
    code, _, body = get(status_url, headers={"Authorization": f"Bearer {token}"}, full=True)
    want(code, 200, "status with the token")
else:
    code, _, body = get(status_url, full=True)
    want(code, 200, "status (admin port)")
cities = {c["city"] for c in json.loads(body)["cities"]}
want({"brisbane", "adelaide"} <= cities, True, "status lists the open cities")

print(f"{passed} passed, {failed} failed")
sys.exit(1 if failed else 0)
