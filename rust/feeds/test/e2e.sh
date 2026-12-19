#!/bin/sh
# Probes a running atp-feeds (home server or Worker) that talks to test/fake_agency.py.
# Usage: test/e2e.sh <base URL> <status URL> [status bearer token]
B=$1; ST=$2; TOK=$3
V=$B/melbourne/api.opendata.transport.vic.gov.au/opendata/public-transport/gtfs/realtime/v1/metro/trip-updates
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
pass=0; fail=0
want() { if [ "$1" = "$2" ]; then pass=$((pass+1)); echo "ok   $3"; else fail=$((fail+1)); echo "FAIL $3 (got $1, want $2)"; fi; }
want "$(code $V)" 200 "live feed, first ask"
ET=$(curl -s -D - -o /dev/null $V | tr -d '\r' | awk -F': ' 'tolower($1)=="etag"{print $2}')
want "$(code -H "If-None-Match: $ET" $V)" 304 "same feed again with its ETag"
want "$(curl -s -D - -o /dev/null $V | tr -d '\r' | awk -F': ' 'tolower($1)=="content-type"{print $2}')" application/x-protobuf "protobuf content type"
want "$(code $B/sydney/api.transport.nsw.gov.au/v1/gtfs/realtime/ferries/sydneyferries)" 503 "agency HTML refused"
want "$(code $B/auckland/api.at.govt.nz/realtime/legacy/tripupdates)" 503 "city without a key"
want "$(code $B/sydney/evil.example.com/steal)" 404 "unknown path"
want "$(code -X POST $V)" 405 "POST refused"
want "$(code $B/melbourne/opendata.transport.vic.gov.au/dataset/3f4e292e-7f8a-4ffe-831f-1953be0fe448/resource/8af7737c-5c9e-4022-aa98-911aa04370a7/download/gtfs.zip)" 302 "open timetable redirected"
want "$(code -r 0-9 $B/sydney/api.transport.nsw.gov.au/v1/gtfs/schedule/sydneytrains)" 206 "keyed timetable, a range"
want "$(code $B/sydney/api.transport.nsw.gov.au/v1/gtfs/schedule/buses)" 200 "keyed timetable, whole"
if [ -n "$TOK" ]; then
  want "$(code $ST)" 404 "status hidden without the token"
  want "$(code -H "Authorization: Bearer $TOK" $ST)" 200 "status with the token"
else
  want "$(code $ST)" 200 "status (admin port)"
fi
echo "$pass passed, $fail failed"; [ $fail -eq 0 ]
