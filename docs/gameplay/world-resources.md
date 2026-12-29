# Ordinary world resource sites: plan, don't dispatch

The world-map calculator is a **read-only, one-trip estimate** for the three basic supplies: grain, timber and herbs. A map resource site is not a city producer. A “farm” meaning another player's territory is not a normal resource site, either.

Choose the resource and enter the stock you have, your goal, the amount **remaining** in that specific site and capacity on one **available** squad (in units of this resource). Verify on the selected site's own card that it is free; by default occupancy is unknown. Use current quantities rather than a theoretical level cap. The planner calculates:

* shortage = max(goal − current stock, 0)
* maximum pickup = min(remaining on site, squad capacity)
* contribution to goal = min(shortage, maximum pickup)
* remaining shortage = shortage − contribution

Example: you want 1,000 grain and have 850. The free site has 325 left and your idle squad can carry 700. Up to 325 may fit in that trip, but only 150 is needed for your goal. A full node, an open card or an available squad is **not** a receipt. The calculator neither locates a site nor dispatches a squad, credits stock or predicts a precise return time. If the site is occupied, its occupancy has not been checked, or the squad is busy, the planner will not propose a load. An occupied node can change before arrival.

## Evidence and bounds

* [The game's publisher listing](https://play.google.com/store/apps/details?id=com.phs.global) describes dispatching gatherers into the wild and lists wood, herbs and food. This describes the mechanic, not the current screen.
* [World map with a grain site, herb site and timber site](https://last-asylum-wiki.com/hero/map.webp), from the [map guide](https://last-asylum-wiki.com/map/). Direct visual check: field tiles with level chips, not city production bubbles. Shared map markers do not identify free capacity, stock receipt or destination ownership.
* [A player's actual site-detail screen](https://kochalog.com/wp-content/uploads/2026/10/last-asylum-field-lumber.png) in [their first-hand playthrough](https://kochalog.com/last-asylum/): the Japanese level-10 timber site shows the current / maximum reserve, a separate occupancy sentence and a distinct gathering control. This records the state of one tile, not a Russian/English label template or proof a squad was dispatched. The same author's two troop info examples illustrate different troop load capacity. Game-build labels are not available in those frames.
* [A player's gathering notes](https://note.com/karakikyudai/n/n333ed1778f83) distinguish world gathering from collecting accumulated city production, and discuss travel, squad capacity and parallel squads. The planner does not assume a movement speed or equal reserves/loads across sites.
* [First-hour playthrough](https://www.youtube.com/watch?v=ap1PRpc-rOU) and players' first-hand reviews in the publisher listing describe moving the doctor and picking up items early in the story. This is **not** dispatching a world gathering squad. The early minigame, monster drops, events, supply chests, diamond mines, occupied tiles and player raids are **not** supported targets of the planner. No footage or game art is redistributed.
