//! The runtime end to end on Linux: a fake LV1 behind the Mixer trait, RTP-MIDI from a
//! real session over loopback, settings and log files in a temporary folder.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rtpmidi::session::{PeerState, Session, SessionConfig};
use tunesync::apply::{Mixer, ParamRead};
use tunesync::tune::*;
use tunesync_host::{Runtime, RuntimeConfig};

/// Tune RT on Ch 43 (A Natural Minor, Rcv) and Ch 45 (Eb Major, Lock).
type Params = BTreeMap<(u32, u32, i32), f64>;

#[derive(Clone, Default)]
struct Lv1(Arc<Mutex<Params>>);

impl Lv1 {
    fn new() -> Self {
        let l = Lv1::default();
        {
            let mut m = l.0.lock().unwrap();
            for (ti, key, scale, rcv) in [(42, 13.0, 3.0, 1.0), (44, 5.0, 2.0, 0.0)] {
                m.insert((0, ti, PARAM_KEY), key);
                m.insert((0, ti, PARAM_SCALE), scale);
                m.insert((0, ti, PARAM_RECEIVE), rcv);
            }
        }
        l
    }
    fn key(&self, ti: u32) -> f64 {
        self.0.lock().unwrap()[&(0, ti, PARAM_KEY)]
    }
    fn scale(&self, ti: u32) -> f64 {
        self.0.lock().unwrap()[&(0, ti, PARAM_SCALE)]
    }
}

impl Mixer for Lv1 {
    fn get(&mut self, tt: u32, ti: u32, slot: u32, ch: i32, cid: i32) -> ParamRead {
        let m = self.0.lock().unwrap();
        let mut r = ParamRead { ok: true, ..Default::default() };
        let here = tt == 0 && slot == 0 && m.contains_key(&(0, ti, PARAM_KEY));
        if !here {
            return r;
        }
        if ch == SLOT_INFO {
            r.text = if cid == CID_SLOT_CODE { "LVLM".into() } else { "Tune RT".into() };
            return r;
        }
        if let Some(v) = m.get(&(0, ti, ch)) {
            r.value = *v;
            let i = *v as u8;
            r.text = match ch {
                PARAM_KEY => key_name(i).unwrap_or("").into(),
                PARAM_SCALE => scale_name(i).unwrap_or("").into(),
                _ => (if i == 1 { "Rcv" } else { "Lock" }).into(),
            };
        }
        r
    }
    fn set(&mut self, tt: u32, ti: u32, _slot: u32, param: i32, v: f64) -> bool {
        self.0.lock().unwrap().insert((tt, ti, param), v);
        true
    }
    fn track_name(&mut self, _tt: u32, ti: u32) -> String {
        if ti == 42 { "Vox 1".into() } else { String::new() }
    }
}

fn wait_for(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn rtp_note_sets_every_unlocked_tune() {
    let dir = std::env::temp_dir().join(format!("tunesync-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lv1 = Lv1::new();
    let rt = Runtime::start(RuntimeConfig::new(&dir, "TuneSync test"), Box::new(lv1.clone()));
    assert!(wait_for(2000, || rt.tunes().len() == 2), "first scan finds both Tunes");
    let t = rt.tunes();
    assert_eq!((t[0].label.as_str(), t[0].name.as_str(), t[0].receive), ("Ch 43", "Vox 1", true));
    assert!(!t[1].receive, "Ch 45 is on Lock");

    // RTP-MIDI on a test port, as the window's switch would; another session already holds
    // that port (macOS's own network MIDI does 5004), so TuneSync moves up a pair.
    let port = 47504u16;
    let other_session = std::net::UdpSocket::bind(("0.0.0.0", port)).unwrap();
    rt.update(|s| {
        s.rtp_enabled = true;
        s.rtp_port = port;
    });
    assert!(wait_for(2000, || rt.rtp().open), "session open: {}", rt.rtp().error);
    assert_eq!((rt.rtp().port, rt.rtp().open_port), (port, port + 2), "the setting, and the pair opened");
    assert!(std::fs::read_to_string(dir.join("settings.ini")).unwrap().contains(&format!("rtp_port={port}")), "settings saved, unchanged");
    let port = port + 2; // where the rig finds TuneSync (DNS-SD advertises this one)

    // A playback rig joins and sends the cue: CC 20 = 4 (Harmonic Minor) + Note On D.
    let rig = Session::new();
    rig.open(SessionConfig { name: "Playback-Mac".into(), port: 47604, ..Default::default() }).unwrap();
    rig.invite("127.0.0.1", port, "");
    assert!(wait_for(3000, || {
        rig.poll(5);
        rt.rtp().peers.iter().any(|p| p.state == PeerState::Connected && p.name == "Playback-Mac")
    }), "the rig is a connected peer");
    assert!(wait_for(1000, || { rig.poll(5); rig.peers().iter().any(|p| p.state == PeerState::Connected) }));
    assert_eq!(rig.send(&[&[0xBF, 20, 4], &[0x9F, 62, 100]]), 1);
    assert!(wait_for(2000, || { rig.poll(5); lv1.key(42) == 3.0 }), "Ch 43 -> D (key {})", lv1.key(42));
    assert_eq!(lv1.scale(42), 4.0, "Harmonic Minor");
    assert_eq!((lv1.key(44), lv1.scale(44)), (5.0, 2.0), "the locked Tune is untouched");
    let st = rt.status();
    assert!(wait_for(1000, || rt.status().changes >= 1));
    let st2 = rt.status();
    assert_eq!((st2.last.label.as_str(), st2.last.source.as_str()), ("D Harmonic Minor", "RTP Playback-Mac"), "{st:?}");
    assert!(st2.last.brief.contains("set 1") && st2.last.brief.contains("1 locked"), "{}", st2.last.brief);

    // Apply now from the window.
    rt.apply_now(tunesync::midi_map::Intent { pitch_class: Some(9), ..Default::default() });
    assert!(wait_for(2000, || lv1.key(42) == 13.0), "Apply now -> A");

    rig.close();
    rt.stop();
    drop(other_session);
    let log = std::fs::read_to_string(dir.join("tunesync.log")).unwrap();
    assert!(log.contains(&format!("UDP {} is taken", port - 2)) && log.contains(&format!("open on UDP {port}/{} instead", port + 1)), "{log}");
    assert!(log.contains("D Harmonic Minor: set 1") && log.contains("skipped 1 locked"), "{log}");
    assert!(log.contains("TuneSync stopping"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Everything TuneSync is set to follows the show file (Flavius, 2026-12-01: "Everything"):
/// each change goes to LV1 for the show, a show's own settings replace the current ones
/// when it loads, and a show without any keeps the current ones and gets them.
#[test]
fn settings_follow_the_show() {
    let dir = std::env::temp_dir().join(format!("tunesync-show-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let sent: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = sent.clone();
    let cfg = RuntimeConfig {
        show: Some(Box::new(move |ini: &str| {
            s2.lock().unwrap().push(ini.to_string());
            Ok(())
        })),
        local_midi: false,
        rtp: false,
        ..RuntimeConfig::new(&dir, "TuneSync test")
    };
    let rt = Runtime::start(cfg, Box::new(Lv1::new()));
    let last = || sent.lock().unwrap().last().cloned().unwrap_or_default();
    let count = || sent.lock().unwrap().len();

    rt.update(|s| s.channel = 3);
    assert!(last().contains("channel=3\n"), "a change goes to the show: {}", last());

    // A show with its own settings: they apply and are saved, and are not sent back.
    let n = count();
    rt.show_loaded(Some("[tune-remote]\nchannel=7\nscale_cc=21\nrtp_peer=192.0.2.41:5004 Main\n"));
    let s = rt.settings();
    assert_eq!((s.channel, s.scale_cc, s.rtp_peers.len()), (7, 21, 1), "the show's settings, all of them");
    let ini = std::fs::read_to_string(dir.join("settings.ini")).unwrap();
    assert!(ini.contains("channel=7\n") && ini.contains("rtp_peer=192.0.2.41:5004 Main"), "saved: {ini}");
    assert_eq!(count(), n, "the show already has them");

    // A show without TuneSync's: the current settings stay, and go into the show.
    rt.show_loaded(None);
    assert_eq!(rt.settings().channel, 7);
    assert_eq!(count(), n + 1);
    assert!(last().contains("channel=7\n") && last().contains("scale_cc=21\n"), "{}", last());

    rt.stop();
    let log = std::fs::read_to_string(dir.join("tunesync.log")).unwrap();
    assert!(log.contains("LV1 loaded a show: its TuneSync settings apply"), "{log}");
    assert!(log.contains("LV1 loaded a show without TuneSync settings: the current ones stay"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}
