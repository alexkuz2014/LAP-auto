# Offline multi-AVD configuration

`lap-multi-config` parses a strict local JSON configuration, checks the exact AVD registration metadata and independent writable directories, and estimates simultaneous resources. It does **not** boot, control or install Android, verify a hypervisor, contact Telegram/Google, read guest/account data, or authenticate an owner. No launch route is supplied here. Each selected profile is a separate local Android environment; sign in yourself through its official UI. Never share credentials or clone userdata.

Example (replace paths with your own existing local writable AVD folders; on Windows escape backslashes or use `C:/...`):

```json
{
  "version": 1,
  "budget": { "ram_mib": 8192, "cpu_millicores": 5000 },
  "instances": [
    { "id": "one", "avd_name": "Profile_1", "writable_avd_dir": "/home/user/.android/avd/Profile_1.avd", "memory_mb": 3072, "cpu_cores": 2 },
    { "id": "two", "avd_name": "Profile_2", "writable_avd_dir": "/home/user/.android/avd/Profile_2.avd", "memory_mb": 3072, "cpu_cores": 2, "expected_grpc_port": null }
  ]
}
```

Only 2–5 explicit distinct IDs, names, writable data directories and expected port numbers are permitted. Port `null`/omitted means private automatic discovery; a supplied nonzero port is only an **expected** discovered port, never a request to expose it. The sum of selected guest RAM and CPU must fit the configured total budget. Each profile's `config.ini` and exact adjacent `<avd_name>.ini` registration must exist and point at that same writable directory. Unknown/duplicate JSON fields, tokens, owner IDs, account fields, and arbitrary launch flags are rejected without echoing their values.

```sh
./lap-multi-check --check-multi multi.json --host-ram-mib 16384 --host-logical-cores 8 --host-free-disk-gib 100 --json
```

Use `lap-multi-check.exe` on Windows, `lap-multi-check` on Linux, when the native archive for this commit has passed CI. The earlier test archive does not include this advanced tool. The host-capacity values are optional caller-supplied numbers, not measurements. Planning adds 1 GiB overhead per guest + 4 GiB host RAM, 2 logical CPU cores, and an estimated 12 GiB writable space per guest + 10 GiB shared image/headroom. Real host acceleration, storage growth, compatibility and performance remain unverified. A supplied host capacity below the configured simultaneous RAM/CPU budget blocks registry preparation. Below-recommended capacity is a warning, not a benchmark. No resource reservation is made.

The GUI/Linux integration may use `parse_multi_config`, `plan_multi_config`, and the aggregate `summary`. Only an already-authenticated local owner who separately approves exactly the selected IDs may call `MultiPlan::approve` to produce `RegistryInput`; the file itself cannot authenticate an owner or authorize launch. The registry must independently validate the trusted backend's actual retained owned process, exact canonical AVD data directory, private authenticated loopback endpoint and resource budget before any control.

Six unit fixtures and an actual executable integration test passed on Linux host, including valid two-profile metadata, insufficient host budget exit status, rejected secret-containing inputs, and untouched synthetic guest files. No device or network.
