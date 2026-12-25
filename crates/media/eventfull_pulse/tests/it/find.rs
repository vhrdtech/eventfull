//! The server's address and the cookie, from an environment made here.

use std::ffi::OsString;
use std::path::Path;

use eventfull_pulse::{Address, Cookie};

fn find(variables: &[(&str, &str)]) -> Option<Address> {
    Address::find(|name| variables.iter().find(|(key, _)| *key == name).map(|(_, value)| OsString::from(value)))
}

#[test]
fn the_server_is_where_the_environment_says() {
    let runtime = ("XDG_RUNTIME_DIR", "/run/user/7");
    assert_eq!(find(&[]), None);
    assert_eq!(find(&[runtime]), Some(Address::new("/run/user/7/pulse/native")));
    assert_eq!(find(&[runtime, ("PULSE_RUNTIME_PATH", "/tmp/p")]), Some(Address::new("/tmp/p/native")));
    let set = |server| find(&[runtime, ("PULSE_SERVER", server)]);
    assert_eq!(set(""), Some(Address::new("/run/user/7/pulse/native")), "set to nothing is not set");
    assert_eq!(set("unix:/a/native"), Some(Address::new("/a/native")));
    assert_eq!(set("/a/native"), Some(Address::new("/a/native")));
    assert_eq!(set("{machine}unix:/a/native tcp:example:4713"), Some(Address::new("/a/native")));
}

#[test]
fn a_server_on_another_machine_is_none() {
    for server in ["tcp:example:4713", "example", "{machine"] {
        assert_eq!(find(&[("XDG_RUNTIME_DIR", "/run/user/7"), ("PULSE_SERVER", server)]), None, "{server}");
    }
}

#[test]
fn the_cookie_is_read_whole_or_not_at_all_and_never_shown() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let file = folder.path().join("cookie");
    let find = |file: &Path| Cookie::find(|name| (name == "PULSE_COOKIE").then(|| file.as_os_str().to_owned()));
    assert_eq!(find(&file), Cookie::none(), "no file");
    std::fs::write(&file, [9; 40]).expect("writes");
    assert_eq!(find(&file), Cookie::none(), "a cut file");
    std::fs::write(&file, [9; 4000]).expect("writes");
    let cookie = find(&file);
    assert_ne!(cookie, Cookie::none());
    assert_eq!(format!("{cookie:?}"), "Cookie");
}
