use std::time::Duration;

use eventfull_module_api::{
    Contract, DeviceKind, DeviceOwned, NeedsOwned, PermissionKindOwned, PermissionOwned, SafeStop, ServedOwned, ShapeOwned, Unfit, VERSION,
    is_id, is_own_group,
};
use exact_units::Bytes;
use ww_usb_id::UsbId;
use ww_version::{FullVersionOwned, VersionOwned, WireVersion};

#[test]
fn a_contract_sets_its_own_limits() {
    const EXPORT: Contract = Contract::new("eventfull_export_api", VERSION, Duration::from_secs(60));
    const MACHINE: Contract = Contract::new("car_api", VERSION, Duration::from_millis(50))
        .with_stop(SafeStop { call: "stop", answer_max: Duration::from_secs(2) })
        .with_exit_max(Duration::from_secs(3))
        .with_credit(Bytes::new(4 << 20))
        .with_devices();

    assert_eq!((EXPORT.credit, MACHINE.credit), (Bytes::new(16 << 10), Bytes::new(4 << 20)));
    assert_eq!((EXPORT.stop, EXPORT.devices, EXPORT.exit_max), (None, false, Duration::from_secs(5)));
    assert_eq!(MACHINE.answer_max, Duration::from_millis(50));
    assert_eq!(
        (MACHINE.stop.map(|s| s.call), MACHINE.devices, MACHINE.exit_max),
        (Some("stop"), true, Duration::from_secs(3))
    );
}

#[test]
fn an_id_is_a_reverse_domain() {
    for good in ["tech.vhrd.mf4", "eventfull.text", "a.b", "org.x-y.z_2"] {
        assert!(is_id(good), "{good}");
    }
    for bad in [
        "",
        "mf4",
        ".a",
        "a.",
        "a..b",
        "Tech.vhrd",
        "a.2b",
        "a.b/c",
        "a.b c",
        "../a.b",
        "a.ü",
    ] {
        assert!(!is_id(bad), "{bad}");
    }
    assert!(!is_id(&format!("a.{}", "b".repeat(200))));
}

#[test]
fn a_group_tells_its_module() {
    assert!(is_own_group("tech.vhrd.mf4", "tech.vhrd.mf4"));
    assert!(is_own_group("tech.vhrd.mf4", "tech.vhrd.mf4.file"));
    assert!(!is_own_group("tech.vhrd.mf4", "tech.vhrd.mf44"));
    assert!(!is_own_group("tech.vhrd.mf4", "eventfull.text"));
}

#[test]
fn a_contract_says_which_shapes_no_host_starts() {
    const EXPORT: Contract = Contract::new("eventfull_export_api", VERSION, Duration::from_secs(60));
    const MACHINE: Contract = EXPORT.with_devices();
    let good = ShapeOwned {
        module: "tech.vhrd.mf4".into(),
        label: "MF4".into(),
        version: "1.0.0".into(),
        licence: "MIT".into(),
        serves: vec![ServedOwned {
            contract: FullVersionOwned { crate_id: EXPORT.id.into(), version: VersionOwned::new(0, 1, 0) },
            wire: VERSION,
            about: vec![],
        }],
        groups: vec![],
        needs: NeedsOwned::default(),
        entries: vec![],
    };
    let changed = |change: fn(&mut ShapeOwned)| {
        let mut shape = good.clone();
        change(&mut shape);
        shape
    };
    assert_eq!(EXPORT.check(&good), Ok(()));

    let other = changed(|shape| shape.serves[0].contract.crate_id = "car_api".into());
    assert_eq!(EXPORT.check(&other), Err(Unfit::NotServed { contract: EXPORT.id }));

    let newer = changed(|shape| shape.serves[0].wire = WireVersion::new(9, 0));
    let unfit = EXPORT.check(&newer).expect_err("another line");
    assert_eq!(unfit, Unfit::WireLine { module: WireVersion::new(9, 0), app: VERSION });
    assert!(unfit.to_string().ends_with("update the app"), "{unfit}");

    let devices = changed(|shape| {
        let kind = DeviceKind::Usb(UsbId { vid: 1, pid: 2 });
        let kind = PermissionKindOwned::Device(DeviceOwned { kind, label: "Radio".into() });
        shape.needs.permissions = vec![PermissionOwned { kind, required: false, reason: "Receives.".into() }];
    });
    assert_eq!(EXPORT.check(&devices), Err(Unfit::Devices { contract: EXPORT.id }));
    assert_eq!(MACHINE.check(&devices), Ok(()));

    let gpu = changed(|shape| {
        shape.needs.permissions = vec![PermissionOwned {
            kind: PermissionKindOwned::Gpu,
            required: true,
            reason: "Fast.".into(),
        }];
    });
    assert_eq!(EXPORT.check(&gpu), Ok(()), "the person decides, not the contract");
}
