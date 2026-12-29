use super::*;
use lap_core::{DeviceAction as A, DeviceResponse as R, ScopedDeviceControl};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn id(raw: &str) -> InstanceId {
    InstanceId::parse(raw).unwrap()
}
fn denied(routes: &TelegramRoutes, user: i64, action: A) -> bool {
    routes
        .dispatch(user, action, &mut |_| panic!("unexpected delivery"))
        .is_err()
}
fn until_revoked(routes: &TelegramRoutes, user: i64) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while !routes.devices(user).is_empty() && Instant::now() < end {
        thread::yield_now();
    }
    routes.devices(user).is_empty()
}

#[test]
fn explicit_grants_no_default_no_cross_owner_or_shared_ui_selection() {
    let roots = Roots::new();
    let (registry, backends) = fixture(
        vec![
            config(owner(1), "a", roots.create("a"), None),
            config(owner(1), "b", roots.create("b"), None),
            config(owner(1), "c", roots.create("c"), None),
            config(owner(2), "d", roots.create("d"), None),
        ],
        limits(4, 4),
    );
    for grants in [
        vec![],
        vec![(3, id("d"))],
        vec![(3, id("missing"))],
        vec![(3, id("a")), (4, id("a"))],
        vec![(0, id("a"))],
    ] {
        assert!(TelegramRoutes::new(registry.clone(), owner(1), grants).is_err());
    }
    let routes = TelegramRoutes::new(
        registry.clone(),
        owner(1),
        vec![(17, id("a")), (17, id("c")), (18, id("b"))],
    )
    .unwrap();
    // Cannot accidentally create a second grant set including the same devices.
    assert!(TelegramRoutes::new(registry.clone(), owner(1), vec![(99, id("a"))]).is_err());
    assert!(routes.devices(17).is_empty());
    assert!(routes.select(17, Some("a")).is_err());
    assert!(routes.begin_polling(&BTreeSet::from([17])).is_err());
    assert!(routes.begin_polling(&BTreeSet::from([17, 18, 19])).is_err());
    routes.begin_polling(&BTreeSet::from([17, 18])).unwrap();
    assert!(routes.begin_polling(&BTreeSet::from([17, 18])).is_err());
    registry.select(owner(1), "b").unwrap(); // remote never reads this selection
    assert_eq!(routes.devices(17), ["a", "c"]);
    assert_eq!(routes.devices(18), ["b"]);
    assert!(routes.devices(19).is_empty());
    assert!(denied(&routes, 17, A::Start));
    assert!(denied(&routes, 18, A::Screen));
    routes.select(17, Some("a")).unwrap();
    routes.select(18, Some("b")).unwrap();
    routes.dispatch(17, A::Start, &mut |_| {}).unwrap();
    routes.dispatch(18, A::Start, &mut |_| {}).unwrap();
    for (chat, target) in [(17, "a"), (18, "b")] {
        routes.dispatch(chat,A::Screen,&mut |reply| {
            assert!(matches!(reply,R::Photo {target:label, frame} if label == target && frame.width == backends[target].marker));
        }).unwrap();
    }
    for action in [
        A::Tap(1, 1),
        A::Swipe(1, 2, 3, 4, 50),
        A::Key(ControlKey::Back),
    ] {
        routes.dispatch(17, action, &mut |_| {}).unwrap();
    }
    assert_eq!(backends["a"].touches.load(Ordering::Acquire), 3);
    assert_eq!(backends["b"].touches.load(Ordering::Acquire), 0);
    for wrong in [Some("b"), Some("missing"), Some("d"), None] {
        routes.select(17, Some("a")).unwrap();
        assert!(routes.select(17, wrong).is_err());
        assert!(denied(&routes, 17, A::Stop));
    }
    routes.select(17, Some("c")).unwrap();
    assert!(denied(&routes, 17, A::Screen)); // never falls back to running A or B
    assert_eq!(registry.selected(owner(1)).unwrap(), Some(id("b")));
    routes.make_private(&id("b")).unwrap();
    assert!(routes.devices(18).is_empty());
    for action in [
        A::Start,
        A::Stop,
        A::Screen,
        A::Status,
        A::Tap(1, 1),
        A::Key(ControlKey::Home),
        A::Swipe(1, 2, 3, 4, 60),
    ] {
        assert!(denied(&routes, 18, action));
    }
    routes.select(17, Some("a")).unwrap();
    routes
        .dispatch(17, A::Status, &mut |reply| {
            assert!(matches!(reply,R::Text(msg) if msg=="a: готово"))
        })
        .unwrap();
    routes.close().unwrap();
    assert!(routes.devices(17).is_empty());
    assert!(denied(&routes, 17, A::Stop));
    assert!(routes.select(17, Some("a")).is_err());
    drop(routes);
    let next = TelegramRoutes::new(registry, owner(1), vec![(17, id("a"))]).unwrap();
    next.begin_polling(&BTreeSet::from([17])).unwrap();
    assert!(denied(&next, 17, A::Status));
    next.end_polling().unwrap();
    assert!(next.begin_polling(&BTreeSet::from([17])).is_err());
}

#[test]
fn privacy_during_capture_drops_result_and_leaves_other_device_alone() {
    let roots = Roots::new();
    let (r, backends) = fixture(
        vec![
            config(owner(1), "a", roots.create("a"), None),
            config(owner(1), "b", roots.create("b"), None),
        ],
        limits(2, 2),
    );
    r.start(owner(1), Some("a")).unwrap();
    let routes =
        Arc::new(TelegramRoutes::new(r, owner(1), vec![(17, id("a")), (18, id("b"))]).unwrap());
    routes.begin_polling(&BTreeSet::from([17, 18])).unwrap();
    routes.select(17, Some("a")).unwrap();
    routes.select(18, Some("b")).unwrap();
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    *backends["a"].screen_barriers.lock().unwrap() = Some((entered.clone(), release.clone()));
    let device = routes.clone();
    let capture = thread::spawn(move || {
        device.dispatch(17, A::Screen, &mut |_| {
            panic!("private frame left registry")
        })
    });
    entered.wait();
    let device = routes.clone();
    let (done, wait) = mpsc::channel();
    let revoke = thread::spawn(move || {
        device.make_private(&id("a")).unwrap();
        done.send(()).unwrap();
    });
    let revoked = until_revoked(&routes, 17);
    assert!(wait.try_recv().is_err()); // local login cannot be admitted while capturing
    routes.dispatch(18, A::Status, &mut |_| {}).unwrap();
    release.wait();
    assert!(revoked);
    assert!(capture.join().unwrap().is_err());
    revoke.join().unwrap();
    wait.recv().unwrap();
}

#[test]
fn close_waits_for_inflight_delivery_and_no_later_dispatch_can_send() {
    let roots = Roots::new();
    let (r, _) = fixture(
        vec![
            config(owner(1), "a", roots.create("a"), None),
            config(owner(1), "b", roots.create("b"), None),
        ],
        limits(2, 2),
    );
    let routes =
        Arc::new(TelegramRoutes::new(r, owner(1), vec![(17, id("a")), (18, id("b"))]).unwrap());
    routes.begin_polling(&BTreeSet::from([17, 18])).unwrap();
    routes.select(17, Some("a")).unwrap();
    routes.select(18, Some("b")).unwrap();
    let (sending, entered) = mpsc::channel();
    let (finish, release) = mpsc::channel();
    let device = routes.clone();
    let dispatch = thread::spawn(move || {
        device.dispatch(17, A::Status, &mut |_| {
            sending.send(()).unwrap();
            release.recv().unwrap();
        })
    });
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let device = routes.clone();
    let (done, wait) = mpsc::channel();
    let close = thread::spawn(move || {
        device.close().unwrap();
        done.send(()).unwrap();
    });
    assert!(until_revoked(&routes, 18));
    assert!(denied(&routes, 18, A::Stop));
    assert!(wait.try_recv().is_err());
    finish.send(()).unwrap();
    dispatch.join().unwrap().unwrap();
    close.join().unwrap();
    wait.recv().unwrap();
    assert!(denied(&routes, 17, A::Screen));
}
