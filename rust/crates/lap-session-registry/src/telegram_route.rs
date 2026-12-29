//! Ephemeral local delegation of exact registry targets. No Telegram updates or
//! remote requests can grant devices, remove privacy, or change the local selection.
use super::{InstanceId, InstanceStatus, OwnerId, Readiness, SessionRegistry};
use lap_core::{ControlError, DeviceAction, DeviceResponse, ScopedDeviceControl};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

fn denied() -> ControlError {
    ControlError::new("Device not selected or unavailable")
}

struct Grant {
    user: i64,
    private: AtomicBool,
    // Held across device call AND synchronous transport delivery. Local privacy
    // must not be announced while a previous photo upload is still in flight.
    activity: Mutex<()>,
}

pub struct TelegramRoutes {
    registry: Arc<SessionRegistry>,
    owner: OwnerId,
    grants: BTreeMap<InstanceId, Grant>,
    selected: BTreeMap<i64, Mutex<Option<InstanceId>>>,
    closed: AtomicBool,
    claimed: AtomicBool,
}

impl TelegramRoutes {
    /// This can only be called by the trusted local caller after explicit
    /// consent for every (Telegram user, device). An allowlist alone is not a
    /// grant. Owned but unlisted devices stay private. No IDs are persisted.
    pub fn new(
        registry: Arc<SessionRegistry>,
        owner: OwnerId,
        grants: Vec<(i64, InstanceId)>,
    ) -> Result<Self, ControlError> {
        if grants.is_empty() || grants.len() > registry.limits.max_slots {
            return Err(denied());
        }
        let mut targets = BTreeMap::new();
        let mut selected = BTreeMap::new();
        for (user, id) in grants {
            if user <= 0
                || !registry
                    .entries
                    .get(&id)
                    .is_some_and(|entry| entry.spec.owner() == owner)
                || targets.contains_key(&id)
            {
                return Err(denied());
            }
            targets.insert(
                id,
                Grant {
                    user,
                    private: false.into(),
                    activity: Mutex::new(()),
                },
            );
            selected.entry(user).or_insert_with(|| Mutex::new(None));
        }
        registry
            .telegram_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| denied())?;
        Ok(Self {
            registry,
            owner,
            grants: targets,
            selected,
            closed: false.into(),
            claimed: false.into(),
        })
    }

    /// Synchronously revoke one device; other grants keep working. Wait on a
    /// worker before allowing private preview/login. A previous send cannot be
    /// recalled. A private target cannot be reopened in this session.
    pub fn make_private(&self, id: &InstanceId) -> Result<(), ControlError> {
        if let Some(grant) = self.grants.get(id) {
            grant.private.store(true, Ordering::Release);
            drop(grant.activity.lock().map_err(|_| denied())?);
        }
        Ok(())
    }

    /// Revoke all new work immediately, then wait for in-flight calls and
    /// deliveries. Retire on teardown, operator / allowlist changes, or any
    /// uncertainty. Only a fresh, explicitly approved session can resume.
    pub fn close(&self) -> Result<(), ControlError> {
        self.closed.store(true, Ordering::Release);
        let mut result = Ok(());
        for grant in self.grants.values() {
            if grant.activity.lock().is_err() {
                result = Err(denied());
            }
        }
        result
    }

    fn active(&self, grant: &Grant) -> bool {
        self.claimed.load(Ordering::Acquire)
            && !self.closed.load(Ordering::Acquire)
            && !grant.private.load(Ordering::Acquire)
    }
}

impl Drop for TelegramRoutes {
    fn drop(&mut self) {
        // Exclusive mutable access proves all calls through this object ended.
        self.registry
            .telegram_active
            .store(false, Ordering::Release);
    }
}

impl ScopedDeviceControl for TelegramRoutes {
    fn begin_polling(&self, allowed: &BTreeSet<i64>) -> Result<(), ControlError> {
        if self.closed.load(Ordering::Acquire) || !self.selected.keys().eq(allowed.iter()) {
            return Err(denied());
        }
        self.claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| denied())
    }

    fn end_polling(&self) -> Result<(), ControlError> {
        self.close()
    }

    fn devices(&self, user: i64) -> Vec<String> {
        self.grants
            .iter()
            .filter(|(_, g)| g.user == user && self.active(g))
            .map(|(id, _)| id.as_str().to_owned())
            .collect()
    }

    fn select(&self, user: i64, target: Option<&str>) -> Result<(), ControlError> {
        let mut selected = self
            .selected
            .get(&user)
            .ok_or_else(denied)?
            .lock()
            .map_err(|_| denied())?;
        *selected = None; // Never keep a formerly selected device after a failed switch.
        let id = InstanceId::parse(target.ok_or_else(denied)?).map_err(|_| denied())?;
        self.grants
            .get(&id)
            .filter(|g| g.user == user && self.active(g))
            .ok_or_else(denied)?;
        *selected = Some(id);
        Ok(())
    }

    fn dispatch(
        &self,
        user: i64,
        action: DeviceAction,
        deliver: &mut dyn FnMut(DeviceResponse),
    ) -> Result<(), ControlError> {
        // Serialize a sender's selection and delivery, not all senders.
        let selected = self
            .selected
            .get(&user)
            .ok_or_else(denied)?
            .lock()
            .map_err(|_| denied())?;
        let id = selected.as_ref().ok_or_else(denied)?;
        let grant = self
            .grants
            .get(id)
            .filter(|g| g.user == user)
            .ok_or_else(denied)?;
        let _activity = grant.activity.lock().map_err(|_| denied())?;
        if !self.active(grant) {
            return Err(denied());
        }
        let target = Some(id.as_str()); // Never resolve the local viewport selection or default target.
        let r = &self.registry;
        let owner = self.owner;
        let result = match action {
            DeviceAction::Status => r.status(owner, target).map(|status| {
                let state = match status {
                    InstanceStatus::Stopped => "остановлено",
                    InstanceStatus::Quarantined => "управление заблокировано",
                    InstanceStatus::Running(Readiness::Ready) => "готово",
                    InstanceStatus::Running(Readiness::Booting) => "загружается",
                    InstanceStatus::Running(Readiness::Unknown) => "готовность неизвестна",
                };
                DeviceResponse::Text(format!("{}: {state}", id.as_str()))
            }),
            DeviceAction::Screen => {
                r.screenshot(owner, target)
                    .map(|frame| DeviceResponse::Photo {
                        target: id.as_str().to_owned(),
                        frame,
                    })
            }
            DeviceAction::Tap(x, y) => r.tap(owner, target, x, y).map(|_| DeviceResponse::Done {
                target: id.as_str().to_owned(),
            }),
            DeviceAction::Swipe(x, y, x2, y2, ms) => {
                r.swipe(owner, target, x, y, x2, y2, ms)
                    .map(|_| DeviceResponse::Done {
                        target: id.as_str().to_owned(),
                    })
            }
            DeviceAction::Key(key) => r.key(owner, target, key).map(|_| DeviceResponse::Done {
                target: id.as_str().to_owned(),
            }),
            DeviceAction::Start => r.start(owner, target).map(|_| DeviceResponse::Done {
                target: id.as_str().to_owned(),
            }),
            DeviceAction::Stop => r.stop(owner, target).map(|_| DeviceResponse::Done {
                target: id.as_str().to_owned(),
            }),
        }
        .map_err(|_| denied())?;
        if !self.active(grant) {
            return Err(denied());
        }
        deliver(result);
        Ok(())
    }
}
