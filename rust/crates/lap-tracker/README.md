# Optional read-only tracker

The provider's [API documentation](https://api.lastasylumtracker.com/docs), checked 2026-12-29, describes a **third-party fan tracker**, not a publisher-endorsed API. Its v1 authenticated read endpoints are used here only for explicit owner requests:

- `GET /v1/players/{uid}`: select basic statistics for one exact UID.
- `GET /v1/alliances/{server}/{tag}`: summarize one alliance and aggregate known power/activity values without listing members, coordinates, shields, or online guesses.

For integration, install a disabled `TrackerExtension::disabled()` by default, or pass a locally supplied key to `TrackerExtension::new(key)`. Never pass a key as a Telegram command or embed it in source, environment examples, logs or URLs. The extension requires the existing private allowlisted core dispatcher. No live calls occur in construction or `/tracker` help.

The API uses a key created in the provider's own panel; the client sends it as a sensitive HTTPS Authorization header and uses an identifying User-Agent. No redirects, proxies, retry loops, background checks, `fresh=1`, map, scanner, squad, caravan or write endpoints. The provider may independently look up an uncached record or update a copy; this client never requests an explicit refresh. The provider documents 1,000 calls/day for free keys and 2,000/day for paid membership, UTC reset. This process conservatively allows 300 calls per UTC day and at least 2 seconds between attempts, counting failures too. These in-memory limits reset on process restart; provider limits still apply. Quota exhaustion/cooldowns suppress further attempts when observed.

Freshness is reported from provider metadata, including unknown age or missing fields, not inferred from game state. `null` activity is unknown; zero is a known value. A roster's returned rows are not necessarily the complete roster. No game authorization, live data availability, or publisher approval is asserted. Tests use synthetic responses and a fake transport; exact live response schemas still require a separately authorized integration check with the owner's valid key.
