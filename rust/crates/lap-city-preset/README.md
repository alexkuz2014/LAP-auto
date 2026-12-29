# Built-in city resource collection preset: offline policy, live gate closed

This crate is a bounded implementation of the **selection and consent policy**
for a future city-ready resource collection preset. No user click recording,
coordinate training, scripts, or repeated action loop. The engine is currently
connected only to a private, in-memory synthetic semantic panel. **It does not
read or operate Last Asylum: Plague.**

## Why the real preset is unavailable

- [Official Android listing](https://play.google.com/store/apps/details?id=com.phs.global&hl=en-US)
  identifies Last Asylum: Plague, package `com.phs.global`, and developer
  37GAMES GLOBAL. The observed English listing showed Android 1.0.137 in its
  technical information on 29 December 2026.
- [Official site](https://www.globallap.com/official_website/index.html?name=official_laas&store=1)
  describes city production and resource gathering. It does not certify the
  precise eligible on-screen button, state, geometry, release or locale.
  Publisher promotional resource-gathering imagery is not a verified city
  READY screenshot; purchasing/dispatch actions must not be inferred from it.
- [Game Terms, §6(19)](https://gpassport.globallap.com/center/ServicePrivacy/customize?keyWord=service_laas)
  prohibit unauthorized bots and automated use. No publisher authorization was
  established. A manual confirmation or valid local ownership does not confer
  permission to automate the game.

Therefore the release gate reports four blockers: publisher authorization,
version/locale/control evidence, a functioning trustworthy native recognizer,
and a verified local device binding. No runtime flag or config can change this
gate; an authorized future source change would have to provide and verify all
four. Real recognition must verify complete current city-ready context, not
just OCR text or an icon; unknown overlays, purchases, login, VIP and troop
dispatch remain ineligible. Real execution would also need a pinned exclusive
frame/viewport lease, local explicit one-shot approval and native screen-to-
control verification, including changed-frame rejection. No hidden or remote
account access, login, payment, repeated harvesting, dismissals, or fallback
coordinates.

## What's implemented and tested

The crate's only public operations are:

- `release_support()`: explicitly unavailable and why.
- `offline_self_check()`: 15 deterministic pass/fail probes on the internal
  synthetic layout, with no external inputs. The fixture labels TRAINING CITY
  and TRAINING COLLECT READY are **invented test-panel labels**, not claims
  about any current game interface.

The engine extracts a bounded semantic snapshot of the fixture's control
spans, applies an exact fixture-local release/locale lexicon, requires a
unique visible city heading and exactly one visible, enabled, unoccluded
button. It derives its hit point from that detected rectangle; shifted
controls change the point automatically. Wrong or duplicate text, wrong role,
missing or incomplete context, unknown screens, overlays, clipping, overlap,
or stale data deny the action. The one-use permit is bound to the exact
immutable capture identity, then checked again before an **in-memory fixture
hit**. It cannot reach Android, a device, OS input or Telegram; a consumed or
changed frame cannot act again. This is semantic fixture verification, not
pixel OCR, not a game UI test, and not a working resource-collection bot.

Run `cargo test --locked -p lap-city-preset` from the workspace. The six tests
cover the fixed self-check, shifted geometry/at most one hit, release/context
rejection, lexicon/role/visibility checks, geometry rejection and exact-frame/
freshness revalidation. No credentials, real accounts, network, game assets,
screenshots, live controllers or platform permission changes are required.
