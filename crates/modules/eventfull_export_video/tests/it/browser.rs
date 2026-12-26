//! Chromium and Firefox play the films, without a window.
//!
//! The test serves a page with the films to a browser of its own profile. The page plays each film to its end, looks at
//! points of two frames and at the sound, and sends back what it saw.

use std::io::{BufRead as _, BufReader, Cursor, ErrorKind, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use eventfull_export_video::{Sound, Sounds, copy_with_mix};

use crate::scene::{film, film_and_growing};

/// The most a browser may send.
const SAID_BYTES_MAX: u64 = 64 * 1024;

/// The longest a browser may take to start and play the films, on a PC with a lot to do.
const ANSWER_MAX: Duration = Duration::from_secs(300);

/// A browser that ends with the test.
struct Browser(Child);

impl Drop for Browser {
    fn drop(&mut self) {
        // one that ended by itself is no fault
        let _ended = self.0.kill();
        let _state = self.0.wait();
    }
}

fn start(program: &str, arguments: &[&str], folder: &Path) -> Option<Browser> {
    let started = Command::new(program)
        .args(arguments)
        .env("HOME", folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(child) => Some(Browser(child)),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("skipped: {program} missing");
            None
        }
        Err(error) => panic!("{program}: {error}"),
    }
}

/// Answers one request; what was posted, if it was that.
fn answer(stream: &TcpStream, films: &[(&str, Vec<u8>)]) -> std::io::Result<Option<String>> {
    let mut reader = BufReader::new(stream.take(SAID_BYTES_MAX));
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut posted = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            posted = value.trim().parse().unwrap_or(0);
        }
    }
    let path = request.split(' ').nth(1).unwrap_or_default().trim_start_matches('/');
    let (kind, body) = match films.iter().find(|(name, _)| *name == path) {
        Some((_, film)) => ("video/mp4", film.as_slice()),
        None => ("text/html; charset=utf-8", include_bytes!("page.html").as_slice()),
    };
    let said = if request.starts_with("POST") {
        let mut said = String::new();
        reader.take(posted).read_to_string(&mut said)?;
        Some(said)
    } else {
        None
    };
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    out.write_all(body)?;
    Ok(said)
}

/// What the page saw in the browser that `open` starts with its address.
fn seen(open: impl FnOnce(&str) -> Option<Browser>) -> Option<String> {
    let mut copy = Cursor::new(Vec::new());
    let both = film(3, Sounds::Both).1;
    copy_with_mix(&mut Cursor::new(&both), &mut copy).expect("copied");
    let (_, one, growing) = film_and_growing(3, Sounds::One(Sound::Data));
    let films = [
        ("film.mp4", one),
        ("both.mp4", both),
        ("copy.mp4", copy.into_inner()),
        ("growing.mp4", growing),
    ];
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}/", listener.local_addr().expect("an address"));
    let _browser = open(&address)?;
    let (tell, told) = mpsc::channel();
    let films = Arc::new(films);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (films, tell) = (films.clone(), tell.clone());
            // a browser opens connections ahead and says nothing on them for long: none may hold up the others
            std::thread::spawn(move || {
                if let Ok(Some(said)) = stream.and_then(|stream| answer(&stream, films.as_ref())) {
                    // the page answers once; what comes later is of a browser that is being ended
                    let _unheard = tell.send(said);
                }
            });
        }
    });
    Some(told.recv_timeout(ANSWER_MAX).expect("the page says what it saw"))
}

/// Whether `colour`, as the page writes it, is `wanted`; a browser's own conversion is a few steps off.
fn is_colour(colour: &str, wanted: [u8; 3]) -> bool {
    let parts: Vec<u8> = colour.split(',').filter_map(|part| part.parse().ok()).collect();
    parts.len() == 3 && parts.iter().zip(wanted).all(|(part, wanted)| part.abs_diff(wanted) <= 6)
}

fn check(said: &str) {
    let films: Vec<Vec<&str>> = said.lines().map(|line| line.split(' ').collect()).collect();
    assert_eq!(films.len(), 4, "{said}");
    for (film, has_voice) in films.iter().zip([false, true, true, false]) {
        let [name, length, size, "ended", first, second, gone, data, voice] = film[..] else {
            panic!("{said}");
        };
        let length: f64 = length.parse().expect("a number");
        assert!((length - 3.0).abs() < 0.1 || name == "growing.mp4" && length > 1.9, "{said}");
        assert_eq!(size, "320x192", "{said}");
        assert!(is_colour(first, [230, 180, 40]), "{name}: the block in frame 30\n{said}");
        // the pictures of the growing film end at frame 59: its last second is not written yet
        assert!(name == "growing.mp4" || is_colour(second, [230, 180, 40]), "{name}: the block in frame 60\n{said}");
        assert!(is_colour(gone, [20, 22, 28]), "{name}: the block moved on\n{said}");
        let strengths = [data, voice].map(|strength| strength.parse::<f64>().expect("a number") > 0.2);
        assert_eq!(strengths, [true, has_voice], "{name}\n{said}");
    }
}

#[test]
fn chromium_plays_the_films() {
    let folder = tempfile::tempdir().expect("a folder");
    let profile = format!("--user-data-dir={}", folder.path().join("profile").display());
    let quiet = [
        "--headless",
        "--mute-audio",
        "--disable-gpu",
        "--no-first-run",
        "--disable-background-networking",
    ];
    let said = seen(|address| start("chromium", &[&quiet[..], &[&profile, address]].concat(), folder.path()));
    if let Some(said) = said {
        check(&said);
    }
}

#[test]
fn firefox_plays_the_films() {
    let folder = tempfile::tempdir().expect("a folder");
    let profile = folder.path().join("profile");
    std::fs::create_dir(&profile).expect("a folder");
    // no sound on the PC's speakers, and no pages of its own
    let settings = [
        r#"user_pref("media.volume_scale", "0.0");"#,
        r#"user_pref("media.autoplay.default", 0);"#,
        r#"user_pref("browser.shell.checkDefaultBrowser", false);"#,
        r#"user_pref("datareporting.policy.dataSubmissionEnabled", false);"#,
        r#"user_pref("app.normandy.enabled", false);"#,
        r#"user_pref("network.captive-portal-service.enabled", false);"#,
    ];
    std::fs::write(profile.join("user.js"), settings.join("\n")).expect("written");
    let profile = profile.to_str().expect("a plain path");
    let said = seen(|address| start("firefox", &["--headless", "--no-remote", "--profile", profile, address], folder.path()));
    if let Some(said) = said {
        check(&said);
    }
}
