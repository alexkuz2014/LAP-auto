# LAP routines — offline training panel

This is a functioning automation runner for an **owned synthetic UI** included
in this crate. It is not a game bot, and it cannot take actions in any other
application. It has no Android, Telegram, account, credential, network,
process-launch, OS-input or game dependencies.

From the Rust workspace:

```sh
cargo run --locked -p lap-routines -- observe --profile demo
cargo run --locked -p lap-routines -- demo --profile demo --approve-local-demo
cargo run --locked -p lap-routines -- demo --profile demo --approve-local-demo --interactive
cargo run --locked -p lap-routines -- demo --profile demo --approve-local-demo --preview-ppm completed.ppm
```

The example opens an in-memory training checklist, verifies the changed screen,
marks it reviewed, then verifies completion. The RGB renderer paints an actual
64×36 pixel panel at every observation. Four independently stored PPM images
in `fixtures/` are its exact visual references. View them in any PPM-compatible
image editor. The optional preview writes the final synthetic frame to a new
file only; it does not overwrite existing files or capture another application.

The job is bound to the exact in-process synthetic panel and explicit profile
alias. It starts only with approval for that run; `observe` is read-only.
No profile or approval is persisted or attached to a real account.

- Interactive commands: `step`, `pause`, `resume`, `cancel`. EOF cancels.
- No observations or mutations occur while paused. Resume requires fresh pixels.
- The full frame and dimensions must match a known reference, not a few pixels.
  An unfamiliar or blocked image ends the job immediately. A different
  recognized screen than the expected one ends the job as well.
- Missing frames and unchanged post-action screens can be observed up to the
  configured bound; actions are not blindly repeated. The default global
  budget is 16 active ticks and 2 retries per stage, at most two mutations in a job.
- Failure and cancellation are terminal; they never advance to another action.
- Scenario fixtures can be selected with `--case normal|blocked|unknown|missing|delayed|stalled|blocked-after-open`.
  These let you test interrupted and unverified outcomes, not live third-party screens.

The recognizer is intentionally exact for this fixed panel. It is **not** a
trained, general-purpose visual detector and is not expected to understand
game screens, delivery/payment prompts, account login, ads, or changing
resolutions. Those are outside the implementation. No game-specific action,
coordinate, input adapter, or gameplay workflow is included. This crate also has an opt-in native desktop entry point: **План →
Лаборатория**. The GUI uses the same bounded runner and its own synthetic RGB
panel; it never starts automatically.

Tests: `cargo test --locked -p lap-routines --all-targets`. Includes actual
RGB reference fixtures, per-profile and per-panel binding, separate
observation verification, no repeated mutation on stalled frames, pause/resume,
cancellation, global and per-stage bounds, and CLI integration tests.
