//! Replay-backed vertical coverage for the agent hardware boundary.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use openlogi_core::config::Config;
use openlogi_core::device::DeviceInventory;
use openlogi_fixture::{
    CassetteExchange, FIXTURE_SCHEMA_VERSION, HidCassette, ReportSupport, RequestMatch,
};
use openlogi_hid::backend::HotplugEvent;
use openlogi_hid::replay::{
    ChannelConnection, NodePresence, OpenOutcome, RawWriterAvailability, ReplayBackend,
    ReplayChannel, ReplayNode, ReplayTopology,
};
use openlogi_hid::{
    ChannelRegistry, DeviceRoute, Dpi, HidppOperation, NodeId, NodeInfo, device_io_channel,
    get_dpi_info_on,
};

use crate::hardware::HardwareContext;
use crate::observable::ObservableState;
use crate::orchestrator::Orchestrator;

use super::{InventoryEvent, InventoryWatcher, spawn_with_hardware};

#[tokio::test]
async fn failed_confirmation_and_repairs_keep_delayed_work_until_recovery() {
    use super::schedule::{DeadlinePurpose, ReconcileTrigger, Schedule, WakeDetector};
    use std::time::{Instant, SystemTime};

    async fn fail(worker: &mut super::InventoryWorker, trigger: ReconcileTrigger) {
        assert!(
            worker
                .complete_enumeration(
                    trigger,
                    Err(openlogi_hid::InventoryError::Hid(
                        openlogi_hid::BackendError::Disconnected
                    )),
                    Instant::now()
                )
                .await
        );
    }

    let backend = Arc::new(
        ReplayBackend::new(
            ReplayTopology {
                nodes: vec![],
                channels: vec![],
            },
            vec![],
        )
        .expect("empty replay topology"),
    );
    let (_signal, device_io) = device_io_channel();
    let hardware = HardwareContext::injected(backend.clone(), device_io.clone());
    let (events, mut published) = tokio::sync::mpsc::unbounded_channel();
    let (_refresh, refresh_requests) = tokio::sync::mpsc::channel(1);
    let (_rescan, rescans) = tokio::sync::mpsc::channel(1);
    let (_notifier, hid_events) = openlogi_hid::inventory::events::event_channel();
    let start = Instant::now();
    let mut worker = super::InventoryWorker {
        events,
        refresh_requests,
        rescans,
        enumerator: hardware.enumerator(),
        hardware,
        state: super::WatchState::default(),
        hotplug: None,
        hid_events,
        schedule: Schedule::new(start),
        wake_detector: WakeDetector::new(SystemTime::now(), start),
        device_io,
        refresh_open: true,
        rescans_open: true,
        probe_cycles: HashMap::new(),
    };
    assert!(worker.reconcile(ReconcileTrigger::Initial).await);
    assert!(matches!(
        published.try_recv().unwrap(),
        InventoryEvent::Snapshot { .. }
    ));
    worker.schedule.request_settings_confirmation(start);
    fail(&mut worker, ReconcileTrigger::SettingsConfirmation).await;
    assert!(
        published.is_empty(),
        "keep the previous inventory after enumeration failure"
    );
    assert_eq!(
        worker.schedule.next_deadline().1,
        DeadlinePurpose::SettingsConfirmation,
        "failure must not consume the only confirmation request"
    );

    // Drive actual scans without sleeping; the scheduler's logical-time tests
    // below cover timer selection and cadence independently of backend I/O.
    fail(&mut worker, ReconcileTrigger::RepairRetry).await;
    for _ in 0..12 {
        let trigger = match worker.schedule.next_deadline().1 {
            DeadlinePurpose::SettingsConfirmation => ReconcileTrigger::SettingsConfirmation,
            DeadlinePurpose::RepairRetry => ReconcileTrigger::RepairRetry,
            DeadlinePurpose::RecoveryScan => break,
        };
        let before = Instant::now();
        fail(&mut worker, trigger).await;
        assert!(
            worker.schedule.next_deadline().0 > before,
            "a failed pass must never leave an immediately due deadline"
        );
    }
    assert_eq!(
        worker.schedule.next_deadline().1,
        DeadlinePurpose::RecoveryScan
    );
    assert!(published.is_empty());

    assert!(worker.reconcile(ReconcileTrigger::RecoveryScan).await);
    assert!(
        matches!(
            published.try_recv().unwrap(),
            InventoryEvent::Snapshot {
                confirms_volatile_settings: true,
                ..
            }
        ),
        "low-frequency recovery must deliver the still-pending confirmation"
    );
}

const CHANNEL: &str = "agent-direct-mouse";
const PRODUCT_ID: u16 = 0xb35b;

#[tokio::test]
async fn replay_inventory_and_authoritative_read_share_one_injected_backend() {
    let node_id = NodeId::from("agent-direct-node".to_string());
    let route = DeviceRoute::Direct {
        vendor_id: 0x046d,
        product_id: PRODUCT_ID,
    };
    let backend = Arc::new(
        ReplayBackend::new(
            direct_topology(node_id.clone()),
            vec![direct_inventory_and_dpi_cassette()],
        )
        .expect("valid agent replay fixture"),
    );
    let (_device_io_signal, device_io) = device_io_channel();
    let hardware = HardwareContext::injected(backend.clone(), device_io);
    let observable = Arc::new(ObservableState::new("test".to_string()));
    let mut orchestrator = Orchestrator::with_hardware(Config::default(), observable, hardware);
    let shared = orchestrator.shared();
    let mut watcher = spawn_with_hardware(shared.hardware(), shared.channel_registry.clone());

    let event = tokio::time::timeout(Duration::from_secs(2), watcher.events.recv())
        .await
        .expect("initial replay inventory must be bounded")
        .expect("inventory watcher must publish its initial snapshot");
    let (inventories, standalone, hid_open_failures) = match event {
        InventoryEvent::Snapshot {
            inventories,
            standalone,
            hid_open_failures,
            ..
        } => (inventories, standalone, hid_open_failures),
        InventoryEvent::Unavailable
        | InventoryEvent::SystemWake
        | InventoryEvent::DeviceWake
        | InventoryEvent::BacklightChanged { .. }
        | InventoryEvent::LockKeyChanged(_) => {
            panic!("initial replay reconciliation must publish a snapshot")
        }
    };
    assert_eq!(inventories.len(), 1);
    assert!(standalone.is_empty());
    assert!(!hid_open_failures);
    assert!(
        shared
            .channel_registry
            .lookup(&route)
            .is_some_and(|channel| channel.matches(&route)),
        "the watcher must publish the exact direct-device route"
    );
    assert!(
        shared
            .channel_registry
            .lookup(&DeviceRoute::Direct {
                vendor_id: 0x046d,
                product_id: PRODUCT_ID + 1,
            })
            .is_none(),
        "registry lookup must remain exact"
    );

    orchestrator.refresh_inventory(&inventories, &standalone, hid_open_failures);
    assert_eq!(orchestrator.inventory(), inventories);

    let dpi = shared
        .device(&route)
        .run(HidppOperation::ReadDpiCapabilities, |channel| async move {
            get_dpi_info_on(&channel).await
        })
        .await
        .expect("authoritative replay DPI read succeeds");
    assert_eq!(dpi.current, Dpi::new(800));
    assert_eq!(
        dpi.capabilities.values(),
        [Dpi::new(400), Dpi::new(800), Dpi::new(1600)]
    );
    assert_eq!(backend.open_count(&node_id).expect("known replay node"), 1);
    let completion = backend
        .channel_completion(CHANNEL)
        .expect("known replay channel");
    assert_eq!(completion.channel_open_count, 1);
    assert!(completion.unmatched_requests.is_empty());
    backend
        .require_complete()
        .expect("inventory and DPI exchanges fully consumed");
}

fn direct_topology(node_id: NodeId) -> ReplayTopology {
    ReplayTopology {
        nodes: vec![ReplayNode {
            info: NodeInfo {
                id: node_id,
                vendor_id: 0x046d,
                product_id: PRODUCT_ID,
                usage_page: 0xff00,
                usage_id: 0x0002,
                name: "Agent Replay Mouse".to_string(),
                manufacturer: Some("Logitech".to_string()),
                serial_number: None,
            },
            presence: NodePresence::Present,
            open_outcome: OpenOutcome::Hidpp,
            channel: Some(CHANNEL.to_string()),
            raw_writer: RawWriterAvailability::Unavailable,
            receiver_slots: Vec::new(),
        }],
        channels: vec![ReplayChannel {
            id: CHANNEL.to_string(),
            connection: ChannelConnection::Connected,
            report_support: ReportSupport::ShortAndLong,
        }],
    }
}

fn direct_inventory_and_dpi_cassette() -> HidCassette {
    let mut exchanges = direct_probe_exchanges();
    exchanges.extend([
        h20(
            short(0xff, 0x00, 0x10, [0, 0, 0]),
            short(0xff, 0x00, 0x10, [4, 0, 0]),
        ),
        h20(
            short(0xff, 0x00, 0x00, [0x22, 0x01, 0]),
            short(0xff, 0x00, 0x00, [0x02, 0, 0]),
        ),
        h20(
            short(0xff, 0x02, 0x00, [0, 0, 0]),
            short(0xff, 0x02, 0x00, [1, 0, 0]),
        ),
        h20(
            short(0xff, 0x02, 0x20, [0, 0, 0]),
            short(0xff, 0x02, 0x20, [0, 0x03, 0x20]),
        ),
        h20(
            short(0xff, 0x02, 0x10, [0, 0, 0]),
            long(
                0xff,
                0x02,
                0x10,
                [
                    0, 0x01, 0x90, 0x03, 0x20, 0x06, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                ],
            ),
        ),
    ]);
    HidCassette {
        schema_version: FIXTURE_SCHEMA_VERSION,
        name: "agent inventory and DPI read".to_string(),
        channel: CHANNEL.to_string(),
        report_support: ReportSupport::ShortAndLong,
        exchanges,
    }
}

/// The feature walk one inventory probe of the replay mouse performs.
fn direct_probe_exchanges() -> Vec<CassetteExchange> {
    vec![
        h20(
            short(0xff, 0x00, 0x10, [0, 0, 0]),
            short(0xff, 0x00, 0x10, [4, 0, 0]),
        ),
        h20(
            short(0xff, 0x00, 0x00, [0x00, 0x01, 0]),
            short(0xff, 0x00, 0x00, [0x01, 0, 0]),
        ),
        h20(
            short(0xff, 0x01, 0x00, [0, 0, 0]),
            short(0xff, 0x01, 0x00, [2, 0, 0]),
        ),
        h20(
            short(0xff, 0x01, 0x10, [1, 0, 0]),
            short(0xff, 0x01, 0x10, [0x00, 0x01, 0]),
        ),
        h20(
            short(0xff, 0x01, 0x10, [2, 0, 0]),
            short(0xff, 0x01, 0x10, [0x22, 0x01, 0]),
        ),
    ]
}

/// A Bluetooth-direct mouse across one idle sleep. macOS tears down a BLE
/// peripheral's HID node when the link drops and publishes a new one, under a
/// new registry id, when it reconnects; both lifetimes speak for the same
/// logical channel, so the cassette holds one probe for each.
struct SleepingMouse {
    backend: Arc<ReplayBackend>,
    before_sleep: NodeId,
    after_wake: NodeId,
}

impl SleepingMouse {
    fn new() -> Self {
        let before_sleep = NodeId::from("agent-ble-mouse-before-sleep".to_string());
        let after_wake = NodeId::from("agent-ble-mouse-after-wake".to_string());
        let mut topology = direct_topology(before_sleep.clone());
        let mut woken = topology.nodes[0].clone();
        woken.info.id = after_wake.clone();
        woken.presence = NodePresence::Absent;
        topology.nodes.push(woken);
        let mut exchanges = direct_probe_exchanges();
        exchanges.extend(direct_probe_exchanges());
        let cassette = HidCassette {
            schema_version: FIXTURE_SCHEMA_VERSION,
            name: "agent BLE mouse across an idle sleep".to_string(),
            channel: CHANNEL.to_string(),
            report_support: ReportSupport::ShortAndLong,
            exchanges,
        };
        let backend = Arc::new(
            ReplayBackend::new(topology, vec![cassette]).expect("valid sleeping-mouse replay"),
        );
        Self {
            backend,
            before_sleep,
            after_wake,
        }
    }

    /// The link drops: the old node leaves the OS tree and its open handle
    /// goes dead.
    fn sleep(&self) {
        self.backend
            .set_node_presence(&self.before_sleep, NodePresence::Absent)
            .expect("known node");
        self.backend
            .set_channel_connection(CHANNEL, ChannelConnection::Disconnected)
            .expect("known channel");
        self.backend.emit_hotplug(HotplugEvent::Disconnected);
    }

    /// The link comes back as a new node.
    fn wake(&self) {
        self.backend
            .set_channel_connection(CHANNEL, ChannelConnection::Connected)
            .expect("known channel");
        self.backend
            .set_node_presence(&self.after_wake, NodePresence::Present)
            .expect("known node");
        self.backend.emit_hotplug(HotplugEvent::Connected);
    }
}

/// Long enough for a hotplug-triggered reconciliation to settle and publish.
const PUBLISH_WINDOW: Duration = Duration::from_secs(5);

/// Shorter than [`PUBLISH_WINDOW`], still well past the watcher's settle
/// delays: a reconciliation the gate failed to hold would publish inside it.
const PAUSED_WINDOW: Duration = Duration::from_secs(1);

/// The first inventory snapshot within `window` that satisfies `wanted`.
/// Repair retries publish their own snapshots, so the one a test waits for is
/// not necessarily the next one.
async fn published_within(
    watcher: &mut InventoryWatcher,
    window: Duration,
    wanted: impl Fn(&[DeviceInventory]) -> bool,
) -> Option<Vec<DeviceInventory>> {
    tokio::time::timeout(window, async {
        loop {
            match watcher.events.recv().await {
                Some(InventoryEvent::Snapshot { inventories, .. }) if wanted(&inventories) => {
                    return inventories;
                }
                Some(
                    InventoryEvent::Snapshot { .. }
                    | InventoryEvent::SystemWake
                    | InventoryEvent::DeviceWake
                    | InventoryEvent::BacklightChanged { .. }
                    | InventoryEvent::LockKeyChanged(_),
                ) => {}
                Some(InventoryEvent::Unavailable) => {
                    panic!("a replay backend never makes enumeration unavailable")
                }
                None => panic!("the inventory watcher stopped"),
            }
        }
    })
    .await
    .ok()
}

async fn published(
    watcher: &mut InventoryWatcher,
    wanted: impl Fn(&[DeviceInventory]) -> bool,
) -> Vec<DeviceInventory> {
    published_within(watcher, PUBLISH_WINDOW, wanted)
        .await
        .expect("the wanted inventory snapshot must arrive")
}

fn has_devices(inventories: &[DeviceInventory]) -> bool {
    !inventories.is_empty()
}

fn direct_route() -> DeviceRoute {
    DeviceRoute::Direct {
        vendor_id: 0x046d,
        product_id: PRODUCT_ID,
    }
}

#[tokio::test]
async fn a_bluetooth_mouse_that_wakes_as_a_new_node_is_published_again() {
    let mouse = SleepingMouse::new();
    let (_device_io_signal, device_io) = device_io_channel();
    let registry = ChannelRegistry::default();
    let mut watcher = spawn_with_hardware(
        HardwareContext::injected(mouse.backend.clone(), device_io),
        registry.clone(),
    );
    let awake = published(&mut watcher, has_devices).await;
    // A capture session still holds the channel when the link drops; the
    // inventory must not need it released to publish the absence.
    let capture = registry
        .lookup(&direct_route())
        .expect("the awake mouse is published");

    mouse.sleep();
    published(&mut watcher, <[DeviceInventory]>::is_empty).await;
    assert!(registry.lookup(&direct_route()).is_none());
    drop(capture);

    mouse.wake();
    let woken = published(&mut watcher, has_devices).await;

    assert_eq!(woken, awake);
    assert!(
        registry.lookup(&direct_route()).is_some(),
        "capture must find a channel for the woken mouse"
    );
    assert_eq!(
        mouse
            .backend
            .open_count(&mouse.after_wake)
            .expect("known node"),
        1,
        "the published channel is the woken node's own open"
    );
}

#[tokio::test]
async fn a_mouse_that_wakes_while_device_io_is_paused_is_published_on_resume() {
    let mouse = SleepingMouse::new();
    let (device_io_signal, device_io) = device_io_channel();
    let registry = ChannelRegistry::default();
    let mut watcher = spawn_with_hardware(
        HardwareContext::injected(mouse.backend.clone(), device_io),
        registry.clone(),
    );
    let awake = published(&mut watcher, has_devices).await;
    mouse.sleep();
    published(&mut watcher, <[DeviceInventory]>::is_empty).await;

    // The mouse wakes while device I/O is paused: the inventory keeps serving
    // its last snapshot, empty here, until the gate reopens.
    assert!(device_io_signal.suspend());
    mouse.wake();
    assert!(
        published_within(&mut watcher, PAUSED_WINDOW, has_devices)
            .await
            .is_none(),
        "a paused gate must not publish the woken mouse"
    );
    assert_eq!(
        mouse
            .backend
            .open_count(&mouse.after_wake)
            .expect("known node"),
        0,
        "a paused gate must not open the woken mouse either"
    );
    assert!(device_io_signal.resume());
    let woken = published(&mut watcher, has_devices).await;

    assert_eq!(woken, awake);
    assert!(registry.lookup(&direct_route()).is_some());
}

/// Windows can drop and re-create a Bluetooth HID node faster than one
/// reconciliation, so the node stays listed while its handle is dead. The
/// enumerator retires the channel after repeated failed probes and reopens it,
/// and the published inventory never shows the mouse offline: only a
/// `DeviceWake` ahead of the snapshot that publishes the replacement makes the
/// orchestrator re-apply the settings the firmware lost.
#[tokio::test]
async fn reopening_a_retired_channel_requests_device_wake_before_its_snapshot() {
    use super::schedule::{ReconcileTrigger, Schedule, WakeDetector};
    use std::time::{Instant, SystemTime};

    let node_id = NodeId::from("agent-stale-mouse".to_string());
    // The replacement is probed inside the cache window, so only the first
    // open walks the feature table.
    let cassette = HidCassette {
        schema_version: FIXTURE_SCHEMA_VERSION,
        name: "agent mouse across a dead handle".to_string(),
        channel: CHANNEL.to_string(),
        report_support: ReportSupport::ShortAndLong,
        exchanges: direct_probe_exchanges(),
    };
    let backend = Arc::new(
        ReplayBackend::new(direct_topology(node_id.clone()), vec![cassette])
            .expect("valid stale-mouse replay"),
    );
    let (_signal, device_io) = device_io_channel();
    let hardware = HardwareContext::injected(backend.clone(), device_io.clone());
    let registry = ChannelRegistry::default();
    let (events, mut published) = tokio::sync::mpsc::unbounded_channel();
    let (_refresh, refresh_requests) = tokio::sync::mpsc::channel(1);
    let (_rescan, rescans) = tokio::sync::mpsc::channel(1);
    let (_notifier, hid_events) = openlogi_hid::inventory::events::event_channel();
    let start = Instant::now();
    let mut worker = super::InventoryWorker {
        events,
        refresh_requests,
        rescans,
        enumerator: hardware.enumerator().with_registry(registry.clone()),
        hardware,
        state: super::WatchState::default(),
        hotplug: None,
        hid_events,
        schedule: Schedule::new(start),
        wake_detector: WakeDetector::new(SystemTime::now(), start),
        device_io,
        refresh_open: true,
        rescans_open: true,
        probe_cycles: HashMap::new(),
    };
    let is_device_wake = |event: &InventoryEvent| matches!(event, InventoryEvent::DeviceWake);

    assert!(worker.reconcile(ReconcileTrigger::Initial).await);
    assert!(
        !drain(&mut published).iter().any(is_device_wake),
        "a first open replaces nothing"
    );

    // The handle dies while the node stays listed: two failed probes retire it.
    backend
        .set_channel_connection(CHANNEL, ChannelConnection::Disconnected)
        .expect("known channel");
    for _ in 0..2 {
        assert!(worker.reconcile(ReconcileTrigger::RepairRetry).await);
    }
    assert!(
        !drain(&mut published).iter().any(is_device_wake),
        "failed probes must not request a re-apply"
    );
    assert!(registry.lookup(&direct_route()).is_none());

    // The mouse answers again on the same node: one pass drains the retired
    // channel, the next opens its replacement.
    backend
        .set_channel_connection(CHANNEL, ChannelConnection::Connected)
        .expect("known channel");
    let mut recovery = Vec::new();
    for _ in 0..2 {
        assert!(worker.reconcile(ReconcileTrigger::RepairRetry).await);
        recovery.extend(drain(&mut published));
    }

    assert_eq!(
        backend.open_count(&node_id).expect("known node"),
        2,
        "the retired channel must have been reopened"
    );
    let wakes: Vec<usize> = recovery
        .iter()
        .enumerate()
        .filter_map(|(at, event)| is_device_wake(event).then_some(at))
        .collect();
    assert_eq!(
        wakes.len(),
        1,
        "the replacement requests exactly one re-apply"
    );
    assert!(
        matches!(
            recovery.get(wakes[0] + 1),
            Some(InventoryEvent::Snapshot { inventories, .. }) if !inventories.is_empty()
        ),
        "DeviceWake must come right before the snapshot that publishes the replacement"
    );
    assert!(
        registry
            .lookup(&direct_route())
            .is_some_and(|channel| channel.matches(&direct_route())),
        "the replacement channel is published"
    );
    backend
        .require_complete()
        .expect("the probe exchanges are consumed");
}

/// A tracing subscriber that records the message of every event it sees, so a
/// test can read what the watcher surfaced.
#[derive(Clone, Default)]
struct EventMessages(Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::Subscriber for EventMessages {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(String);

        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    use std::fmt::Write as _;
                    let _ = write!(self.0, "{value:?}");
                }
            }
        }

        let mut message = Message(String::new());
        event.record(&mut message);
        self.0.lock().unwrap().push(message.0);
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// The loop P5 is about. A node stays listed while its channel is dead, so the
/// enumerator retires the channel and reopens it, pass after pass, and the
/// published inventory never shows the node offline. Each retirement is counted
/// per node: a node whose retirements cross the threshold inside the window is
/// surfaced once, not again on every cycle.
#[test]
fn a_node_that_keeps_getting_retired_is_surfaced_once_per_threshold_crossing() {
    use super::schedule::{ReconcileTrigger, Schedule, WakeDetector};
    use std::time::{Instant, SystemTime};

    let node_id = NodeId::from("agent-stale-mouse".to_string());
    let cassette = HidCassette {
        schema_version: FIXTURE_SCHEMA_VERSION,
        name: "agent mouse across a dead handle".to_string(),
        channel: CHANNEL.to_string(),
        report_support: ReportSupport::ShortAndLong,
        exchanges: direct_probe_exchanges(),
    };
    let backend = Arc::new(
        ReplayBackend::new(direct_topology(node_id.clone()), vec![cassette])
            .expect("valid stale-mouse replay"),
    );
    let log = EventMessages::default();
    let cycles = super::PROBE_CYCLE_THRESHOLD + 1;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test runtime starts");

    // The watcher's own thread in production; this thread here, so the
    // subscriber installed for the closure sees everything it logs.
    //
    // `tracing` caches, per call site and for the whole process, whether the
    // site is enabled. While only one dispatcher is alive that decision is
    // taken on whichever thread reaches a site first, and a parallel test's
    // thread has no subscriber: it would retire "retiring its channel before
    // reopen" for every thread, this one included. A second live dispatcher
    // makes every later decision consult the registered dispatchers instead,
    // which are both this test's.
    let registered = tracing::Dispatch::new(log.clone());
    tracing::subscriber::with_default(log.clone(), || {
        runtime.block_on(async {
            let (_signal, device_io) = device_io_channel();
            let hardware = HardwareContext::injected(backend.clone(), device_io.clone());
            let registry = ChannelRegistry::default();
            let (events, mut published) = tokio::sync::mpsc::unbounded_channel();
            let (_refresh, refresh_requests) = tokio::sync::mpsc::channel(1);
            let (_rescan, rescans) = tokio::sync::mpsc::channel(1);
            let (_notifier, hid_events) = openlogi_hid::inventory::events::event_channel();
            let start = Instant::now();
            let mut worker = super::InventoryWorker {
                events,
                refresh_requests,
                rescans,
                enumerator: hardware.enumerator().with_registry(registry.clone()),
                hardware,
                state: super::WatchState::default(),
                hotplug: None,
                hid_events,
                schedule: Schedule::new(start),
                wake_detector: WakeDetector::new(SystemTime::now(), start),
                device_io,
                refresh_open: true,
                rescans_open: true,
                probe_cycles: HashMap::new(),
            };
            assert!(worker.reconcile(ReconcileTrigger::Initial).await);
            let _ = drain(&mut published);

            // Retire/reopen cycle after retire/reopen cycle. With the channel
            // dead, two failed probes retire it; with it answering again, one
            // pass drains the retired channel and the next opens its replacement.
            for _ in 0..cycles {
                backend
                    .set_channel_connection(CHANNEL, ChannelConnection::Disconnected)
                    .expect("known channel");
                for _ in 0..2 {
                    assert!(worker.reconcile(ReconcileTrigger::RepairRetry).await);
                }
                backend
                    .set_channel_connection(CHANNEL, ChannelConnection::Connected)
                    .expect("known channel");
                for _ in 0..2 {
                    assert!(worker.reconcile(ReconcileTrigger::RepairRetry).await);
                }
                let _ = drain(&mut published);
            }
        });
    });
    drop(registered);

    let messages = log.0.lock().unwrap().clone();
    let retirements = messages
        .iter()
        .filter(|message| message.contains("retiring its channel before reopen"))
        .count();
    assert_eq!(
        retirements, cycles,
        "the enumerator must have retired the channel once per cycle"
    );
    let surfaced: Vec<&String> = messages
        .iter()
        .filter(|message| message.contains("probe unstable"))
        .collect();
    assert_eq!(
        surfaced.len(),
        1,
        "one event for {retirements} retirements, got {surfaced:?}"
    );
    assert!(
        surfaced[0].contains(&format!(
            "— {} channel retirements in",
            super::PROBE_CYCLE_THRESHOLD
        )),
        "the event carries the count: {}",
        surfaced[0]
    );
}

/// The tracker under a clock the test moves: retirements inside the window
/// cross the threshold exactly once, retirements that have left the window
/// stop counting, and a node that calmed down crosses again.
#[test]
fn probe_tracker_surfaces_once_per_threshold_crossing() {
    use std::time::Instant;

    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let mut tracker = super::ProbeCycleTracker::default();
    let crossing = Some(super::PROBE_CYCLE_THRESHOLD);

    // One retirement a second, well inside the window: only the one that
    // reaches the threshold is an event.
    for second in 0..8u64 {
        assert_eq!(
            tracker.record_retirement(at(second)),
            (usize::try_from(second).unwrap() + 1 == super::PROBE_CYCLE_THRESHOLD)
                .then_some(super::PROBE_CYCLE_THRESHOLD),
            "retirement at +{second}s"
        );
    }

    // Retirements from a moment ago are still inside the window, so a node
    // that keeps failing stays above the threshold: not a new crossing.
    assert_eq!(tracker.record_retirement(at(601)), None);

    // The node rests until every retirement before that one has left the
    // window (the last was at +7 s), then starts failing again. The +601 s
    // retirement still counts, so the fifth of the new run crosses once more.
    assert_eq!(
        tracker.record_retirement(at(608)),
        None,
        "the window starts over"
    );
    for second in 609..611 {
        assert_eq!(
            tracker.record_retirement(at(second)),
            None,
            "retirement at +{second}s"
        );
    }
    assert_eq!(
        tracker.record_retirement(at(611)),
        crossing,
        "a node that calmed down crosses again"
    );
    assert_eq!(tracker.record_retirement(at(612)), None);
}

/// The tracker under a steady cadence, the clock moved by the test. A
/// retirement every 120 s to 150 s keeps exactly five inside the window, so
/// the count sits at the threshold instead of crossing it: that is one event,
/// not one per retirement.
#[test]
fn probe_tracker_stays_one_event_on_a_cadence_that_sits_at_the_threshold() {
    use super::{PROBE_CYCLE_THRESHOLD, PROBE_CYCLE_WINDOW, ProbeCycleTracker};
    use std::time::Instant;

    let events_in_six_hours = |cadence: u64| {
        let start = Instant::now();
        let mut tracker = ProbeCycleTracker::default();
        (0..6 * 3600)
            .step_by(usize::try_from(cadence).unwrap())
            .filter(|second| {
                tracker
                    .record_retirement(start + Duration::from_secs(*second))
                    .is_some()
            })
            .count()
    };
    for cadence in [121, 135, 150] {
        assert_eq!(
            events_in_six_hours(cadence),
            1,
            "a retirement every {cadence} s"
        );
    }
    // Faster, the count passes the threshold and stays above it: one crossing
    // all the same. Slower, it never gets there.
    assert_eq!(events_in_six_hours(120), 1);
    assert_eq!(events_in_six_hours(151), 0);

    // After a crossing, the count hovers at the threshold and dips to three
    // without the node ever calming down to the re-arm level: still the one
    // crossing.
    let start = Instant::now();
    let at = |second: u64| start + Duration::from_secs(second);
    let mut tracker = ProbeCycleTracker::default();
    let mut events = 0;
    for second in [0, 1, 2, 3, 4, 601, 603, 605, 1202, 1203, 1204, 1205] {
        events += usize::from(tracker.record_retirement(at(second)).is_some());
    }
    assert_eq!(
        events, 1,
        "one crossing while the count hovers at the threshold"
    );

    // The node rests until the window is empty, then fails again: the fifth
    // of the new run crosses once more.
    let rested = 1205 + PROBE_CYCLE_WINDOW.as_secs() + 1;
    for offset in 0..PROBE_CYCLE_THRESHOLD {
        let second = rested + u64::try_from(offset).unwrap();
        events += usize::from(tracker.record_retirement(at(second)).is_some());
    }
    assert_eq!(events, 2, "a node that calmed down crosses again");
}

/// After a wake the capture watchdog can find a direct channel dead long
/// before inventory's own probes would (#2020). Its report must wake the
/// worker, which retires the channel without probing it and reopens it, with
/// the same single `DeviceWake` as the probe-driven path above.
#[tokio::test]
async fn a_capture_dead_channel_report_wakes_the_worker_and_replaces_the_channel() {
    use super::schedule::{ReconcileTrigger, Schedule, WakeDetector};
    use std::time::{Instant, SystemTime};

    let node_id = NodeId::from("agent-dead-report-mouse".to_string());
    let cassette = HidCassette {
        schema_version: FIXTURE_SCHEMA_VERSION,
        name: "agent mouse reported dead by capture".to_string(),
        channel: CHANNEL.to_string(),
        report_support: ReportSupport::ShortAndLong,
        exchanges: direct_probe_exchanges(),
    };
    let backend = Arc::new(
        ReplayBackend::new(direct_topology(node_id.clone()), vec![cassette])
            .expect("valid dead-report replay"),
    );
    let (_signal, device_io) = device_io_channel();
    let hardware = HardwareContext::injected(backend.clone(), device_io.clone());
    let registry = ChannelRegistry::default();
    let (events, mut published) = tokio::sync::mpsc::unbounded_channel();
    let (_refresh, refresh_requests) = tokio::sync::mpsc::channel(1);
    let (_rescan, rescans) = tokio::sync::mpsc::channel(1);
    let (_notifier, hid_events) = openlogi_hid::inventory::events::event_channel();
    let start = Instant::now();
    let mut worker = super::InventoryWorker {
        events,
        refresh_requests,
        rescans,
        enumerator: hardware.enumerator().with_registry(registry.clone()),
        hardware,
        state: super::WatchState::default(),
        hotplug: None,
        hid_events,
        schedule: Schedule::new(start),
        wake_detector: WakeDetector::new(SystemTime::now(), start),
        device_io,
        refresh_open: true,
        rescans_open: true,
        probe_cycles: HashMap::new(),
    };
    let is_device_wake = |event: &InventoryEvent| matches!(event, InventoryEvent::DeviceWake);

    assert!(worker.reconcile(ReconcileTrigger::Initial).await);
    drain(&mut published);
    let stale = registry
        .lookup(&direct_route())
        .expect("direct route published");

    assert!(registry.report_dead(&stale));
    let trigger = tokio::time::timeout(Duration::from_secs(1), worker.next_trigger())
        .await
        .expect("the report wakes the worker");
    assert_eq!(trigger, ReconcileTrigger::DeadChannel);
    assert!(worker.reconcile(trigger).await);
    assert!(
        registry.lookup(&direct_route()).is_none(),
        "the reported channel is withdrawn in that same pass"
    );
    drop(stale);

    let mut recovery = drain(&mut published);
    for _ in 0..2 {
        assert!(worker.reconcile(ReconcileTrigger::RepairRetry).await);
        recovery.extend(drain(&mut published));
    }

    assert_eq!(
        backend.open_count(&node_id).expect("known node"),
        2,
        "the reported channel must have been reopened"
    );
    assert_eq!(
        recovery
            .iter()
            .filter(|event| is_device_wake(event))
            .count(),
        1,
        "the replacement requests exactly one re-apply"
    );
    assert!(
        registry.lookup(&direct_route()).is_some(),
        "the replacement channel is published"
    );
}

fn drain(
    published: &mut tokio::sync::mpsc::UnboundedReceiver<InventoryEvent>,
) -> Vec<InventoryEvent> {
    std::iter::from_fn(|| published.try_recv().ok()).collect()
}

fn h20(request: Vec<u8>, response: Vec<u8>) -> CassetteExchange {
    CassetteExchange {
        request_match: RequestMatch::Hidpp20,
        request,
        response: Some(response),
        required: true,
    }
}

fn short(device: u8, feature: u8, function: u8, payload: [u8; 3]) -> Vec<u8> {
    vec![
        0x10, device, feature, function, payload[0], payload[1], payload[2],
    ]
}

fn long(device: u8, feature: u8, function: u8, payload: [u8; 16]) -> Vec<u8> {
    let mut report = vec![0x11, device, feature, function];
    report.extend_from_slice(&payload);
    report
}
