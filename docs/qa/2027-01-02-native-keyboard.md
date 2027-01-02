# Native keyboard readback on Windows (2027-01-02)

**Scope.** The portable UI launched a real disposable AOSP API 34 x86_64 Android Emulator from the same “Войти в Google” button used for visible Android. No Play account, password, ADB, installed test APK, guest injection API, saved screenshots, account automation, or private logs. These are clean Windows Server 2025 hosted VMs, not the owner's laptop.

**Procedure.** Prepare an ordinary SDK copy with the official packages, confirm acceleration, and create the AVD with avdmanager and “no” for custom hardware, without a device-model override. In the control keep `hw.keyboard=no` unchanged; for the second disposable AVD change only this one metadata field to `yes` before first boot. Each job independently boots and tests its own guest and waits for teardown. These are matching recipes, not consecutive measurements on one physical machine.

The native LAP UI clicks its visible launch button. The driver requires a foreground HWND belonging to this test's own emulator descendant in its unique SDK path, searches only the isolated AOSP launcher's apps field, and finds a before frame without the fixed marker. It sends fixed Win32 **scan codes** with `SendInput` and independently looks for the complete marker in the guest window via a pinned local OCR binary. It never uses paste, Unicode input, ADB typing or the Google form. No captured frame or arbitrary OCR text leaves the job.

| Stock property | Actual outcome | Evidence |
| --- | --- | --- |
| `hw.keyboard=no` | Native window and launcher target found. Complete nine-letter marker was not seen over the 25-second readback interval. The test deliberately failed its positive assertion; owned-process cleanup passed. | [Stock job](https://github.com/alexkuz2014/LAP-auto/actions/runs/53243663725/job/164884526160) |
| `hw.keyboard=yes` | Visible guest text `sunflower` was absent before native keystrokes and recognized after. Owned-process cleanup passed. | [Enabled job](https://github.com/alexkuz2014/LAP-auto/actions/runs/53243663725/job/164884525919) |

The 943 ms observation in the enabled case **includes deliberate key pacing, screen capture, polling, and OCR**. It is not a measure of per-key latency, FPS, real keyboard hardware, or game performance. The cases do not cover Unicode IME, clipboard, every keyboard layout, Google's form, account authentication, physical GPU behavior, or retained data after a shutdown. The separate managed Play AVD verification is needed to establish that the real app's repair button produced the correct setting; these two AOSP jobs alone do not prove that.
