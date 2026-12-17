use super::*;
use std::sync::atomic::AtomicUsize;

fn signal(state: &DeviceNotifyState) {
    // SAFETY: same immutable state as the OS callback, kept alive by caller.
    // All ignored callback parameters may be null in this test.
    unsafe {
        changed(
            HCMNOTIFICATION::default(),
            std::ptr::from_ref(state).cast(),
            CM_NOTIFY_ACTION(0),
            std::ptr::null(),
            0,
        );
    }
}

#[test]
fn ten_notifications_in_under_100ms_produce_one_trailing_refresh() {
    let (tx, rx) = bounded(1);
    let state = Arc::new(DeviceNotifyState {
        changes: Arc::new(AtomicU64::new(0)),
        wake: tx,
    });
    let stop = Arc::new(AtomicBool::new(false));
    let (done, ready) = bounded(4);
    let c = state.changes.clone();
    let s = stop.clone();
    let worker = thread::spawn(move || {
        debounce(rx, c, s, || {
            done.send(Instant::now()).unwrap();
        })
    });
    // No event during an idle quiet period.
    assert!(
        ready
            .recv_timeout(QUIET + Duration::from_millis(30))
            .is_err()
    );
    for _ in 0..9 {
        signal(&state);
    }
    thread::sleep(Duration::from_millis(50));
    let last = Instant::now();
    signal(&state);
    let when = ready.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(when.duration_since(last) >= QUIET - Duration::from_millis(12));
    assert_eq!(state.changes.load(Ordering::Acquire), 10);
    assert!(matches!(
        ready.recv_timeout(QUIET + Duration::from_millis(20)),
        Err(RecvTimeoutError::Timeout)
    ));
    stop.store(true, Ordering::Release);
    signal(&state);
    worker.join().unwrap();
}

#[test]
fn continuous_changes_cannot_defer_refresh_indefinitely() {
    let (wake, rx) = bounded(1);
    let state = DeviceNotifyState {
        changes: Arc::new(AtomicU64::new(0)),
        wake,
    };
    let count = state.changes.clone();
    let (tx, done) = bounded(2);
    let stop = Arc::new(AtomicBool::new(false));
    let halted = stop.clone();
    let worker = thread::spawn(move || {
        debounce(rx, count, halted, || {
            let _ = tx.try_send(());
        })
    });
    let start = Instant::now();
    loop {
        signal(&state);
        if done.recv_timeout(Duration::from_millis(40)).is_ok() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    assert!(start.elapsed() >= MAX_BURST - Duration::from_millis(30));
    stop.store(true, Ordering::Release);
    signal(&state);
    worker.join().unwrap();
}

#[test]
fn registration_failure_after_callback_joins_and_releases_state() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut weak = None;
    let result = DeviceChangeWatcher::create(
        move || {
            count.fetch_add(1, Ordering::Relaxed);
        },
        |state| {
            weak = Some(Arc::downgrade(&state));
            signal(&state);
            Err(io::ErrorKind::PermissionDenied.into())
        },
    );
    assert!(result.is_err());
    assert!(weak.unwrap().upgrade().is_none());
    assert_eq!(Arc::strong_count(&calls), 1);
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn immediate_drop_reclaims_context_and_joins_native_worker() {
    let marker = Arc::new(());
    let held = marker.clone();
    let mut weak = None;
    let watcher = DeviceChangeWatcher::create(
        move || {
            let _ = &held;
        },
        |state| {
            weak = Some(Arc::downgrade(&state));
            Registration::new(state)
        },
    )
    .unwrap();
    assert!(weak.as_ref().unwrap().upgrade().is_some());
    drop(watcher);
    assert!(weak.unwrap().upgrade().is_none());
    assert_eq!(Arc::strong_count(&marker), 1);
}
