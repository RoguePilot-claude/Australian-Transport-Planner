package au.trainplanner.routing

/**
 * Where the user wants to change trains.
 *
 * - Change at one station: [alightAt] and [boardAt] are the same.
 * - Walking link, such as Town Hall to Flinders Street: they differ, and the walk time
 *   comes from the timetable's footpaths.
 * - [boardLine], if set, is the line the next train must be on, for example
 *   "change at Caulfield onto a Frankston train". Without it the planner takes whatever
 *   leaves first, which at Caulfield could just be the next tunnel train.
 */
data class Interchange(val alightAt: Int, val boardAt: Int, val boardLine: String? = null) {
    val isWalk: Boolean get() = alightAt != boardAt

    fun label(tt: Timetable): String = buildString {
        append("Change at ${tt.station(alightAt).name}")
        if (isWalk) append(", walk to ${tt.station(boardAt).name}")
        if (boardLine != null) append(", ${vehicleName(boardLine)}")
    }
}

fun List<Interchange>.label(tt: Timetable): String =
    mapIndexed { i, ic -> ic.label(tt).let { if (i == 0) it else it.replaceFirstChar(Char::lowercase) } }
        .joinToString(", then ")

/** One row of the side-by-side comparison. A null journey means no service fits. */
data class RouteOption(
    val label: String,
    /** The changes the user pinned for this row, in order. Empty for "Fastest". */
    val interchanges: List<Interchange>,
    val journey: Journey?,
    /** True when these changes give exactly the same trains as the fastest trip. */
    val sameAsFastest: Boolean = false,
)

class Planner(private val tt: Timetable) {
    private val router = ConnectionScanRouter(tt)

    /** Fastest trip, with the router free to change wherever it likes. */
    fun fastest(origin: Int, destination: Int, departAfter: Seconds): Journey? =
        router.earliestArrival(origin, destination, departAfter)

    fun via(origin: Int, destination: Int, departAfter: Seconds, interchange: Interchange): Journey? =
        via(origin, destination, departAfter, listOf(interchange))

    /**
     * Fastest trip that changes at each of [interchanges], in order, and wherever else it
     * needs to in between. Because waiting at a station is always allowed, chaining the
     * earliest arrival of each part gives the earliest arrival for the whole pinned route.
     */
    fun via(origin: Int, destination: Int, departAfter: Seconds, interchanges: List<Interchange>): Journey? {
        val legs = mutableListOf<Leg>()
        var from = origin
        var readyAt = departAfter
        var line: String? = null
        if (origin == destination) return null
        for (ic in interchanges) {
            if (from == ic.alightAt) {
                // Already there (a change pinned at the origin, or the same station twice): no
                // ride to route, and no change time since no train was left. "Change at the
                // origin onto line X" just means "board line X here".
                if (ic.isWalk) {
                    val secs = tt.walkSeconds(ic.alightAt, ic.boardAt) ?: return null
                    legs += Leg.Walk(ic.alightAt, ic.boardAt, readyAt, readyAt + secs)
                    readyAt += secs
                }
                from = ic.boardAt
                line = ic.boardLine ?: line
                continue
            }
            val part = router.earliestArrival(from, ic.alightAt, readyAt, firstLine = line) ?: return null
            legs += part.legs
            if (ic.isWalk) {
                val secs = tt.walkSeconds(ic.alightAt, ic.boardAt) ?: return null
                legs += Leg.Walk(ic.alightAt, ic.boardAt, part.arrival, part.arrival + secs)
                readyAt = part.arrival + secs
            } else {
                readyAt = part.arrival + tt.minChangeSeconds[ic.alightAt]
            }
            from = ic.boardAt
            line = ic.boardLine
        }
        // A change pinned at the destination itself: the trip already ends there.
        if (from == destination && legs.isNotEmpty()) return Journey(legs)
        val last = router.earliestArrival(from, destination, readyAt, firstLine = line) ?: return null
        legs += last.legs
        return Journey(legs)
    }

    /**
     * Changes worth offering, in three kinds:
     *  1. a station where a train from the origin meets a train to the destination;
     *  2. a walking link between such stations (State Library to Melbourne Central, Town
     *     Hall to Flinders Street, Arden to North Melbourne);
     *  3. a station on the way where you can switch to another line that doesn't serve
     *     the origin, such as Caulfield onto a Frankston train into the City Loop. The rest
     *     of the trip is then left free, so it may include one more change.
     */
    fun suggestInterchanges(origin: Int, destination: Int): List<Interchange> {
        val fromOrigin = tt.stationsSharingATripWith(origin) - origin - destination
        val toDestination = tt.stationsSharingATripWith(destination) - destination
        val result = LinkedHashSet<Interchange>()
        for (s in fromOrigin) if (s in toDestination) result.add(Interchange(s, s))
        for (s in fromOrigin) {
            for (f in tt.footpathsFrom[s]) {
                if (f.to in toDestination) result.add(Interchange(s, f.to))
            }
        }
        val originLines = tt.linesWithoutChangingFrom(origin)
        for (s in fromOrigin) {
            // Replacement buses aren't a choice: they run instead of trains, and the router uses
            // them anyway where they are the only service.
            for (line in tt.linesAt(s) - originLines) {
                if (!Timetable.isReplacementBus(line)) result.add(Interchange(s, s, line))
            }
        }
        return result.toList()
    }

    /**
     * The comparison the app shows: the overall fastest trip first, then one row per
     * suggested change, sorted by arrival time. Rows that turn out identical to each other
     * are merged; a row identical to the fastest trip stays, flagged, so it's still visible.
     * Switch-line suggestions (kind 3) that find no trip, or arrive more than
     * [maxExtraMinutes] after the fastest, are dropped to keep the list short.
     */
    fun compare(
        origin: Int,
        destination: Int,
        departAfter: Seconds,
        interchanges: List<Interchange> = suggestInterchanges(origin, destination),
        maxExtraMinutes: Int = 45,
    ): List<RouteOption> {
        val bestJourney = fastest(origin, destination, departAfter)
        val best = RouteOption("Fastest", emptyList(), bestJourney)
        val limit = bestJourney?.let { it.arrival + maxExtraMinutes * 60 }
        val rows = interchanges
            .map { RouteOption(it.label(tt), listOf(it), via(origin, destination, departAfter, it)) }
            .filter { row ->
                val ic = row.interchanges.single()
                ic.boardLine == null || (row.journey != null && (limit == null || row.journey.arrival <= limit))
            }
            .sortedWith(
                compareBy<RouteOption, Int?>(nullsLast()) { it.journey?.arrival }
                    .thenBy { it.journey?.changes }
                    .thenBy { it.label },
            )
        val seen = HashSet<List<Leg>>()
        val unique = rows
            .filter { it.journey == null || seen.add(it.journey.legs) }
            .map { it.copy(sameAsFastest = it.journey != null && it.journey.legs == bestJourney?.legs) }
        return listOf(best) + unique
    }
}
