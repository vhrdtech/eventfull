//! The PC's cameras from copies of its files: a scratch folder, never the PC's own.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use eventfull_camera_in::{Access, HolderOwned};
use eventfull_camera_v4l2::{Roots, cameras, listed};
use tempfile::TempDir;

struct Pc {
    scratch: TempDir,
}

impl Pc {
    fn new() -> Self {
        Self { scratch: tempfile::tempdir().expect("a scratch folder") }
    }

    fn roots(&self) -> Roots {
        let at = |name: &str| self.scratch.path().join(name);
        Roots {
            sys: at("sys"),
            udev: at("udev"),
            dev: at("dev"),
            proc: at("proc"),
        }
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.scratch.path().join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a scratch folder");
        fs::write(path, text).expect("a scratch file");
    }

    fn link(&self, from: &str, to: &str) {
        let (from, to) = (self.scratch.path().join(from), self.scratch.path().join(to));
        fs::create_dir_all(from.parent().expect("a parent")).expect("a scratch folder");
        symlink(to, from).expect("a link");
    }

    /// A webcam at `port` with `serial`: the video devices `first` for pictures and the one after it for metadata.
    fn webcam(&self, port: &str, serial: &str, first: u32) {
        let usb = format!("sys/devices/usb1/{port}");
        for (name, text) in [
            ("idVendor", "1209"),
            ("idProduct", "0001"),
            ("serial", serial),
            ("busnum", "1"),
            ("devpath", "2"),
        ] {
            if !text.is_empty() {
                self.write(&format!("{usb}/{name}"), text);
            }
        }
        self.write(&format!("{usb}/{port}:1.0/marker"), "");
        for index in 0..2 {
            let number = first + index;
            let class = format!("sys/class/video4linux/video{number}");
            self.write(&format!("{class}/name"), "Example Webcam\n");
            self.write(&format!("{class}/index"), &index.to_string());
            self.write(&format!("{class}/dev"), &format!("81:{number}\n"));
            self.link(&format!("{class}/device"), &format!("{usb}/{port}:1.0"));
        }
    }
}

fn allowed(_: &Path) -> Access {
    Access::Allowed
}

fn ids(pc: &Pc) -> Vec<String> {
    cameras(&pc.roots()).into_iter().map(|found| found.camera.id).collect()
}

#[test]
fn a_pc_without_cameras_has_none() {
    assert_eq!(listed(&Pc::new().roots(), allowed), []);
}

#[test]
fn a_webcam_is_one_camera_with_its_serial_in_its_id() {
    let pc = Pc::new();
    pc.webcam("1-2", "A1B2", 0);
    let found = cameras(&pc.roots());
    assert_eq!(found.len(), 1, "its second device gives no pictures: {found:?}");
    assert_eq!(found[0].camera.id, "v4l2:usb:1209:0001:A1B2:0");
    assert_eq!(found[0].camera.name, "Example Webcam");
    assert_eq!(found[0].camera.bus, "1-2:1.0");
    assert_eq!((found[0].node.clone(), found[0].numbers), (pc.roots().dev.join("video0"), [81, 0]));
}

#[test]
fn udev_s_note_of_what_a_device_can_do_wins() {
    let pc = Pc::new();
    pc.webcam("1-2", "A1B2", 0);
    pc.write("udev/c81:0", "S:v4l/by-id/x\nE:ID_V4L_CAPABILITIES=:video_output:\n");
    pc.write("udev/c81:1", "E:ID_V4L_CAPABILITIES=:capture:\n");
    assert_eq!(ids(&pc), ["v4l2:usb:1209:0001:A1B2:1"]);
}

#[test]
fn cameras_without_a_serial_of_their_own_are_told_apart_by_their_port() {
    let pc = Pc::new();
    pc.webcam("1-2", "SN0001", 0);
    pc.webcam("1-3", "SN0001", 2);
    pc.webcam("1-4", "", 4);
    assert_eq!(
        ids(&pc),
        [
            "v4l2:usb:1209:0001:@1-4:1.0:0",
            "v4l2:usb:1209:0001:SN0001:0@1-2:1.0",
            "v4l2:usb:1209:0001:SN0001:0@1-3:1.0"
        ]
    );
}

#[test]
fn names_and_numbers_that_cannot_be_are_passed_over() {
    let pc = Pc::new();
    for name in ["video", "videoX", "v4l-subdev0", "video0"] {
        pc.write(&format!("sys/class/video4linux/{name}/dev"), "81:0");
    }
    pc.write("sys/class/video4linux/video1/dev", "81");
    pc.write("sys/class/video4linux/video2/dev", "81:-1");
    assert_eq!(ids(&pc), ["v4l2:video0:0"]);
}

#[test]
fn the_programs_with_a_camera_open_are_named() {
    let pc = Pc::new();
    pc.webcam("1-2", "A1B2", 0);
    pc.write("proc/4711/comm", "a-browser\n");
    pc.link("proc/4711/fd/3", "dev/video0");
    pc.link("proc/4711/fd/4", "dev/video0");
    pc.link("proc/4712/fd/3", "dev/null");
    pc.write("proc/uptime", "1");
    let listed = listed(&pc.roots(), |_| Access::Denied);
    assert_eq!(listed[0].holders, [HolderOwned { process: 4711, name: "a-browser".to_owned() }]);
    assert_eq!(listed[0].access, Access::Denied);
}
