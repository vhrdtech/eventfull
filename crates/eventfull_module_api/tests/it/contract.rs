use std::time::Duration;

use eventfull_module_api::{Contract, SafeStop, VERSION, is_id, is_own_group};

#[test]
fn a_contract_sets_its_own_limits() {
    const EXPORT: Contract = Contract::new("eventfull_export_api", VERSION, Duration::from_secs(60));
    const MACHINE: Contract = Contract::new("car_api", VERSION, Duration::from_millis(50))
        .with_stop(SafeStop { call: "stop", answer_max: Duration::from_secs(2) })
        .with_exit_max(Duration::from_secs(3))
        .with_devices();

    assert_eq!((EXPORT.stop, EXPORT.devices, EXPORT.exit_max), (None, false, Duration::from_secs(1)));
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
