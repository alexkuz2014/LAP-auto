//! Avoid drawing a second GL dashboard every 150 ms while the user is in the
//! official Android window. This is a *host dashboard* interval, not Android's
//! frame rate. Input/focus events and the owned-session exit wake it sooner.
use super::*;

impl LapApp {
    pub(super) fn controller_repaint_interval(&self, focused: Option<bool>) -> Duration {
        let passive_login = focused == Some(false)
            && self.tab == Tab::Overview && self.privacy.mode() == LOGIN
            && self.runtime.as_ref().is_some_and(|r| r.ready && !r.settings.headless)
            && !self.busy && !self.stop_requested && !self.local_ui.busy;
        if passive_login {
            // Safety poll for other queues. The separate liveness watch stays at 2 s
            // and notifies the GUI immediately if the owned visible session ends.
            Duration::from_secs(2)
        } else {
            Duration::from_millis(150)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_passive_unfocused_login_backs_off_until_an_os_or_worker_event() {
        let fast = Duration::from_millis(150);
        let mut app = LapApp::new();
        app.emulator_path = "fixture-sdk".into();
        app.avd_name = "Test_AVD".into();
        let settings = app.launch_settings(false).unwrap();
        app.runtime = Some(RuntimeInfo {
            control: Arc::new(ManagedEmulator::new(settings.config()).unwrap()), settings, ready: true,
        });
        let epoch = app.privacy.set(LOGIN);
        assert_eq!(app.controller_repaint_interval(Some(false)), Duration::from_secs(2));
        for focus in [Some(true), None] { assert_eq!(app.controller_repaint_interval(focus), fast); }
        app.busy = true;
        assert_eq!(app.controller_repaint_interval(Some(false)), fast);
        app.busy = false;
        app.tab = Tab::Tools;
        assert_eq!(app.controller_repaint_interval(Some(false)), fast);
        app.tab = Tab::Overview;
        app.runtime.as_mut().unwrap().settings.headless = true;
        assert_eq!(app.controller_repaint_interval(Some(false)), fast);
        app.runtime.as_mut().unwrap().settings.headless = false;
        app.tx.send(Event::VisibleStatus(epoch, Some(VisibleProcessStatus::NotRunning), None)).unwrap();
        app.drain_events(&egui::Context::default());
        assert!(app.runtime.is_none());
        assert_eq!(app.controller_repaint_interval(Some(false)), fast);
    }
}
