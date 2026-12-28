use super::*;
use crate::statistics::{self, set_enabled};
use serde_json::{Value, json};
use std::sync::{Barrier, atomic::AtomicUsize};

const START: u64 = 1_800_000_000;
const ID: &str = "3f3f217a-15cf-46b2-b610-8e5559b2a623";
static ALLOWED: AtomicBool = AtomicBool::new(true);

fn offer() -> Value {
    json!({
        "offerId": ID,
        "version": "1.0.0",
        "source": "automatic",
        "platform": "windows-x64",
        "createdAt": START
    })
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let dir = base.join("BirchHub/profile");
    let path = base.join("Birch/HubOffer/v1.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, offer().to_string()).unwrap();
    (root, dir, path)
}

fn never(_: &[u8]) -> Result<()> {
    panic!("unexpected conversion")
}

#[test]
fn exact_wire_format_has_no_time_or_installation_identifier() {
    let (_root, dir, path) = fixture();
    let queue = Conversions::default();
    let mut reports = vec![];
    for event in [Event::Opened, Event::EditorLaunched] {
        for _ in 0..2 {
            queue
                .attempt(&dir, event, START, START + 30, &ALLOWED, |bytes| {
                    reports.push(serde_json::from_slice::<Value>(bytes)?);
                    Ok(())
                })
                .unwrap();
        }
    }
    assert!(!dir.join(statistics::FILE).exists());
    let mut expected = offer();
    expected.as_object_mut().unwrap().remove("createdAt");
    expected["event"] = json!("opened");
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0], expected);
    expected["event"] = json!("editor_launched");
    assert_eq!(reports[1], expected);
    let mut replacement = offer();
    replacement["offerId"] = json!(Uuid::new_v4().to_string());
    replacement["source"] = json!("help");
    fs::write(path, replacement.to_string()).unwrap();
    queue
        .attempt(
            &dir,
            Event::Opened,
            START + 1,
            START + LIFETIME - 1,
            &ALLOWED,
            |bytes| {
                reports.push(serde_json::from_slice(bytes)?);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(reports.len(), 3);
    assert_eq!(reports[2]["source"], "help");
    assert_eq!(reports[2]["offerId"], replacement["offerId"]);
}

#[test]
fn expired_missing_future_and_replaced_offers_are_not_reported() {
    let (_root, dir, path) = fixture();
    let queue = Conversions::default();
    for (occurred, now) in [
        (0, START),
        (START, START - 1),
        (START - 1, START - 1),
        (START - 1, START + 30),
        (START, START + LIFETIME),
        (START, START + LIFETIME + 1),
    ] {
        queue
            .attempt(&dir, Event::Opened, occurred, now, &ALLOWED, never)
            .unwrap();
    }
    assert!(!path.exists());
    queue
        .attempt(&dir, Event::Opened, START, START, &ALLOWED, never)
        .unwrap();
}

#[test]
fn invalid_inputs_cannot_control_the_payload() {
    let (_root, dir, path) = fixture();
    let queue = Conversions::default();
    let try_send = || queue.attempt(&dir, Event::Opened, START, START, &ALLOWED, never);
    for (key, value) in [
        ("offerId", json!("00000000-0000-0000-0000-000000000000")),
        ("offerId", json!("3f3f217a-15cf-46b2-f610-8e5559b2a623")),
        ("offerId", json!("3f3f217a-15cf-16b2-b610-8e5559b2a623")),
        ("offerId", json!("not-an-id")),
        ("version", json!("broken")),
        ("version", json!("0.1.0")),
        ("version", json!("1.0.0+private")),
        ("source", json!("custom")),
        ("platform", json!("windows-arm64")),
        ("path", json!("C:\\some.exe")),
        ("createdAt", json!(0)),
        ("createdAt", json!(-1)),
    ] {
        let mut data = offer();
        data[key] = value;
        fs::write(&path, data.to_string()).unwrap();
        assert!(try_send().is_err(), "{key}");
    }
    fs::write(&path, format!("{:1025}", offer().to_string())).unwrap();
    assert!(try_send().is_err());
    fs::write(&path, "{}").unwrap();
    assert!(try_send().is_err());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    try_send().unwrap();
    set_enabled(&dir, false).unwrap();
    assert!(path.is_dir());
}

#[test]
fn settings_failure_and_opt_out_cancel_pending_conversions_and_erase_the_offer() {
    let (_root, dir, path) = fixture();
    let queue = Conversions::default();
    let send =
        |permit: &AtomicBool| queue.attempt(&dir, Event::Opened, START, START, permit, never);
    send(&AtomicBool::new(false)).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(statistics::FILE), "{}").unwrap();
    assert!(send(&ALLOWED).is_err());
    set_enabled(&dir, false).unwrap();
    assert!(!path.exists());
    fs::write(&path, offer().to_string()).unwrap();
    send(&ALLOWED).unwrap();
    assert!(!statistics::enabled(&dir).unwrap());
    assert!(!path.exists());
    set_enabled(&dir, true).unwrap();
    send(&ALLOWED).unwrap();
}

#[test]
fn failed_delivery_can_retry_on_next_action_without_blocking_opt_out() {
    let (_root, dir, path) = fixture();
    let queue = Conversions::default();
    let mut delivered = false;
    assert!(
        queue
            .attempt(&dir, Event::Opened, START, START, &ALLOWED, |_| {
                anyhow::bail!("offline")
            })
            .is_err()
    );
    queue
        .attempt(&dir, Event::Opened, START, START, &ALLOWED, |_| {
            delivered = true;
            set_enabled(&dir, false)
        })
        .unwrap();
    assert!(delivered);
    assert!(!path.exists());
}

#[test]
fn simultaneous_actions_reserve_only_one_delivery() {
    let (_root, dir, _path) = fixture();
    let queue = Conversions::default();
    let barrier = Barrier::new(4);
    let count = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                queue
                    .attempt(&dir, Event::Opened, START, START, &ALLOWED, |_| {
                        count.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    })
                    .unwrap();
            });
        }
    });
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[cfg(unix)]
#[test]
fn linked_offer_directory_is_never_read_or_removed() {
    let (root, dir, path) = fixture();
    let real = root.path().join("other");
    let linked = path.parent().unwrap();
    fs::rename(linked, &real).unwrap();
    std::os::unix::fs::symlink(&real, linked).unwrap();
    Conversions::default()
        .attempt(&dir, Event::Opened, START, START, &ALLOWED, never)
        .unwrap();
    set_enabled(&dir, false).unwrap();
    assert!(real.join("v1.json").is_file());
}
