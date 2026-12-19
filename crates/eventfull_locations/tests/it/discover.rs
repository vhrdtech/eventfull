//! Discovery over temp mount points: drives plugged in and pulled, new markers, paths healed, the watch thread.

use std::sync::mpsc;
use std::time::Duration;

use eventfull_locations::{Change, Locations, Offline, POLL_MIN, Refresh, ScanRoot, Watch, WatchError, WatchSettings, scan};

use crate::{ANY, OWN, add_in, base_in};

/// A drive plugged in shows online, pulled offline, plugged in at another mount point heals its path; the base is
/// never moved.
#[test]
fn a_drive_shows_online_offline_and_healed_as_it_is_plugged_and_pulled() {
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    std::fs::create_dir(&media).unwrap();
    let roots = [ScanRoot::Mounts(media.clone())];
    let locations = base_in(ANY, dir.path());
    let drive = add_in(&locations, &media, "usb");
    let base = locations.base();

    let first = locations.refresh(&roots);
    assert_eq!(first.changes, vec![Change::Online(base.id), Change::Online(drive.id)]);
    assert!(!first.seen_changed);
    assert_eq!(locations.refresh(&roots), Refresh::default());

    // pulled: its mount point goes away
    let pulled = dir.path().join("pulled");
    std::fs::rename(&drive.root, &pulled).unwrap();
    assert_eq!(locations.refresh(&roots).changes, vec![Change::Offline(drive.id, Offline::NoMarker)]);
    assert_eq!(locations.refresh(&roots), Refresh::default());

    // plugged in again, mounted under another name
    let again = media.join("usb1");
    std::fs::rename(&pulled, &again).unwrap();
    let healed = locations.refresh(&roots);
    assert_eq!(
        healed.changes,
        vec![
            Change::Healed { id: drive.id, from: drive.root.clone(), to: again.clone() },
            Change::Online(drive.id)
        ]
    );
    assert!(healed.seen_changed);
    assert_eq!(locations.location(drive.id).unwrap().root, again);
    assert_eq!(locations.base(), base);
}

/// A drive made on another PC is a location the first time a scan finds it, at a mount's root or one folder down;
/// another library's drive is not, where the app keeps libraries apart.
#[test]
fn a_new_drive_is_seen_without_a_step() {
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    let elsewhere = base_in(ANY, &dir.path().join("pc2"));
    let at_root = add_in(&elsewhere, &media, "ssd");
    let below = add_in(&elsewhere, &media.join("disk"), "Scopewright");
    let roots = [ScanRoot::Mounts(media.clone()), ScanRoot::Mount(media.join("disk"))];
    assert_eq!(scan(&ANY, &roots).len(), 2, "each marker once");

    let here = base_in(ANY, dir.path());
    let refresh = here.refresh(&roots);
    let mut changes = refresh.changes.clone();
    changes.sort_by_key(|c| format!("{c:?}"));
    let mut want = vec![
        Change::Online(here.base().id),
        Change::New(at_root.id),
        Change::Online(at_root.id),
        Change::New(below.id),
        Change::Online(below.id),
    ];
    want.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(changes, want);
    assert!(refresh.seen_changed);
    let mut seen = here.seen();
    seen.sort_by_key(|l| l.name.clone());
    assert_eq!(seen, vec![below.clone(), at_root.clone()]);
    assert_eq!(here.refresh(&roots), Refresh::default());

    // unmade and made again on the other PC: a new location, the old one offline
    elsewhere.remove(at_root.id).unwrap();
    let renamed = Locations::new(ANY, elsewhere.base(), Vec::new()).unwrap();
    let remade = renamed.add(&at_root.root, "ssd 2", crate::NOW).unwrap();
    assert_ne!(remade.id, at_root.id);
    let after = here.refresh(&roots);
    assert!(
        after.changes.contains(&Change::Offline(at_root.id, Offline::OtherMarker { found: remade.id })),
        "{after:?}"
    );
    assert!(after.changes.contains(&Change::New(remade.id)), "{after:?}");

    let theirs = base_in(OWN, &dir.path().join("pc3"));
    let foreign = add_in(&theirs, &dir.path().join("other_media"), "theirs");
    let ours = base_in(OWN, &dir.path().join("pc4"));
    let found = ours.refresh(&[ScanRoot::Mounts(dir.path().join("other_media"))]);
    assert_eq!(found.changes, vec![Change::Online(ours.base().id)]);
    assert!(ours.location(foreign.id).is_none());
}

#[test]
fn a_marker_renamed_on_another_pc_renames_the_location() {
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    let locations = base_in(ANY, dir.path());
    let drive = add_in(&locations, &media, "usb");
    let marker = media.join("usb").join(ANY.marker);
    let text = std::fs::read_to_string(&marker).unwrap().replace("name = \"usb\"", "name = \"Archive\"");
    std::fs::write(&marker, text).unwrap();
    let refresh = locations.refresh(&[ScanRoot::Mounts(media)]);
    assert!(refresh.seen_changed);
    assert_eq!(locations.location(drive.id).unwrap().name, "Archive");
}

#[test]
fn a_scan_passes_over_missing_mount_points() {
    let dir = tempfile::tempdir().unwrap();
    let roots = [ScanRoot::Mounts(dir.path().join("none")), ScanRoot::Mount(dir.path().join("none2"))];
    assert_eq!(scan(&ANY, &roots).len(), 0);
    let system = ScanRoot::system();
    if cfg!(target_os = "linux") {
        assert!(
            system.contains(&ScanRoot::Mounts("/mnt".into())) && system.contains(&ScanRoot::Mounts("/media".into())),
            "{system:?}"
        );
    }
}

/// The watch reports a drive plugged in within its poll interval, and stops when dropped.
#[test]
fn the_watch_reports_a_drive_plugged_in() {
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    std::fs::create_dir(&media).unwrap();
    let elsewhere = base_in(ANY, &dir.path().join("pc2"));
    let drive = add_in(&elsewhere, &dir.path().join("shelf"), "usb");
    let locations = base_in(ANY, dir.path());

    assert!(matches!(
        Watch::start(locations.clone(), WatchSettings { poll: Duration::ZERO, roots: Vec::new() }, drop),
        Err(WatchError::Poll { .. })
    ));
    let (tx, rx) = mpsc::sync_channel(16);
    let settings = WatchSettings { poll: POLL_MIN, roots: vec![ScanRoot::Mounts(media.clone())] };
    let watch = Watch::start(locations.clone(), settings, move |refresh| {
        // the test may have stopped listening: the watch keeps going until it is dropped
        tx.send(refresh).ok();
    })
    .unwrap();
    let first = rx.recv().unwrap();
    assert_eq!(first.changes, vec![Change::Online(locations.base().id)]);

    std::fs::rename(&drive.root, media.join("usb")).unwrap();
    let plugged = rx.recv().unwrap();
    assert_eq!(plugged.changes, vec![Change::New(drive.id), Change::Online(drive.id)]);
    assert!(plugged.seen_changed);
    drop(watch);
    assert!(rx.recv().is_err(), "the watch's thread ended with its callback");
}
