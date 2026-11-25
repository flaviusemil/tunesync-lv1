//! Discovery, apply (Lock, layout checks, read-back) and the engine end to end, against
//! a fake LV1. The cases are the C++ core_test's (branch feature/windows-shell), ported.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tunesync::apply::*;
use tunesync::engine::Engine;
use tunesync::log::{Level, LogRing};
use tunesync::midi_map::Intent;
use tunesync::settings::Settings;
use tunesync::tune::*;

#[derive(Default, Clone)]
struct FakeSlot {
    name: String,
    code: String,
    params: BTreeMap<i32, f64>,
    text_override: BTreeMap<i32, String>, // a "Tune update" that reshuffled params
    /// The slot's bypass as LV1 reads it: 0 in, 1 bypassed (anything else: an LV1 that
    /// doesn't answer it).
    bypass: f64,
}

#[derive(Default)]
struct FakeMixer {
    slots: BTreeMap<(u32, u32, u32), FakeSlot>,
    names: BTreeMap<(u32, u32), String>,
    refuse: BTreeSet<(u32, u32, u32, i32)>, // sets LV1 accepts but silently ignores
    refuse_bypass: BTreeSet<(u32, u32, u32)>,
    gets: usize,
    sets: usize,
    /// LV1's system tempo; None = can't be read (an LV1 without it).
    tempo: Option<f64>,
    /// set_tempo is taken but nothing changes
    tempo_stuck: bool,
}

impl FakeMixer {
    fn tune(&mut self, tt: u32, ti: u32, slot: u32, key: u8, scale: u8, receive: bool) -> &mut FakeSlot {
        self.tune_code(tt, ti, slot, key, scale, receive, "LVLM")
    }
    #[allow(clippy::too_many_arguments)]
    fn tune_code(&mut self, tt: u32, ti: u32, slot: u32, key: u8, scale: u8, receive: bool, code: &str) -> &mut FakeSlot {
        let s = self.slots.entry((tt, ti, slot)).or_default();
        s.name = "Tune RT".into();
        s.code = code.into();
        s.params = [(PARAM_KEY, key as f64), (PARAM_SCALE, scale as f64), (PARAM_RECEIVE, if receive { 1.0 } else { 0.0 }), (41, 1.0)].into();
        s.text_override.clear();
        s.bypass = 0.0;
        s
    }
    fn text_of(param: i32, v: f64) -> String {
        let i = v as u8;
        match param {
            PARAM_KEY => key_name(i).unwrap_or(""),
            PARAM_SCALE => scale_name(i).unwrap_or(""),
            PARAM_RECEIVE => {
                if i != 0 {
                    "Rcv"
                } else {
                    "Lock"
                }
            }
            _ => "",
        }
        .into()
    }
    fn key(&self, tt: u32, ti: u32, slot: u32) -> u8 {
        self.slots[&(tt, ti, slot)].params[&PARAM_KEY] as u8
    }
    fn scale(&self, tt: u32, ti: u32, slot: u32) -> u8 {
        self.slots[&(tt, ti, slot)].params[&PARAM_SCALE] as u8
    }
    fn bypass(&self, tt: u32, ti: u32, slot: u32) -> f64 {
        self.slots[&(tt, ti, slot)].bypass
    }
}

impl Mixer for FakeMixer {
    fn get(&mut self, tt: u32, ti: u32, slot: u32, ch: i32, cid: i32) -> ParamRead {
        self.gets += 1;
        let mut r = ParamRead { ok: true, ..Default::default() }; // LV1 answers empty slots with empty text
        let Some(s) = self.slots.get(&(tt, ti, slot)) else { return r };
        if ch == SLOT_INFO {
            r.text = match cid {
                CID_SLOT_NAME => s.name.clone(),
                CID_SLOT_CODE => s.code.clone(),
                _ => String::new(),
            };
            if cid == CID_SLOT_BYPASS {
                r.value = s.bypass;
            }
            return r;
        }
        if cid != CID_VALUE {
            return r;
        }
        match s.params.get(&ch) {
            None => r.value = -1.0,
            Some(v) => {
                r.value = *v;
                r.text = s.text_override.get(&ch).cloned().unwrap_or_else(|| Self::text_of(ch, *v));
            }
        }
        r
    }
    fn set(&mut self, tt: u32, ti: u32, slot: u32, param: i32, v: f64) -> bool {
        self.sets += 1;
        if self.refuse.contains(&(tt, ti, slot, param)) {
            return true; // accepted, silently not applied
        }
        match self.slots.get_mut(&(tt, ti, slot)) {
            Some(s) => {
                s.params.insert(param, v);
                true
            }
            None => false,
        }
    }
    fn set_slot(&mut self, tt: u32, ti: u32, slot: u32, cid: i32, v: f64) -> bool {
        self.sets += 1;
        if cid != CID_SLOT_BYPASS {
            return false;
        }
        if self.refuse_bypass.contains(&(tt, ti, slot)) {
            return true; // accepted, silently not applied
        }
        match self.slots.get_mut(&(tt, ti, slot)) {
            Some(s) => {
                s.bypass = v;
                true
            }
            None => false,
        }
    }
    fn track_name(&mut self, tt: u32, ti: u32) -> String {
        self.names.get(&(tt, ti)).cloned().unwrap_or_default()
    }
    fn tempo(&mut self) -> Option<f64> {
        self.tempo
    }
    fn set_tempo(&mut self, bpm: f64) -> bool {
        if self.tempo.is_none() {
            return false;
        }
        if !self.tempo_stuck {
            self.tempo = Some(bpm);
        }
        true
    }
}

fn note(ch: u8, n: u8, vel: u8) -> [u8; 3] {
    [0x90 | (ch - 1), n, vel]
}
fn cc(ch: u8, c: u8, v: u8) -> [u8; 3] {
    [0xB0 | (ch - 1), c, v]
}
fn intent(pc: Option<u8>, scale: Option<u8>) -> Intent {
    Intent { pitch_class: pc, scale, ..Default::default() }
}

#[test]
fn discovery_and_apply() {
    let mut m = FakeMixer::default();
    m.names.insert((0, 42), "Vox 1".into());
    m.tune(0, 42, 0, 13, 3, true); // Ch 43: A Natural Minor
    m.tune(0, 43, 2, 5, 2, true); // Ch 44 slot 3: Eb Major (flat speller)
    m.tune(0, 44, 0, 8, 2, false); // Ch 45: F# Major, Lock
    m.tune_code(1, 0, 1, 1, 2, true, "LVLS"); // Gp 1 slot 2: C# Major, stereo
    m.slots.insert((0, 10, 0), FakeSlot { name: "PSE".into(), code: "VXPM".into(), ..Default::default() });
    let found = discover(&mut m, &default_ranges());
    assert_eq!(found.len(), 4);
    assert_eq!(found[0].where_, "Ch 43 Vox 1");
    assert_eq!((found[0].key, found[0].scale, found[0].receive), (Some(13), Some(3), true));
    assert_eq!(found[1].where_, "Ch 44 (slot 3)");
    assert!(!found[2].receive && found[2].layout_ok, "lock read");
    assert_eq!(found[3].where_, "Gp 1 (slot 2)");
    assert_eq!((found[0].label.as_str(), found[0].name.as_str()), ("Ch 43", "Vox 1"));
    assert_eq!((found[1].label.as_str(), found[1].name.as_str()), ("Ch 44", ""));

    // the C#/Db note + Natural Minor
    let r = apply(&mut m, &found, &intent(Some(1), Some(3)), Spelling::Sharp);
    assert_eq!(m.key(0, 42, 0), 1, "A (natural) -> default sharps: C#");
    assert_eq!(m.key(0, 43, 2), 2, "Eb (flat) -> Db");
    assert_eq!(m.key(1, 0, 1), 1, "C# stays sharp");
    assert_eq!((m.key(0, 44, 0), m.scale(0, 44, 0)), (8, 2), "locked untouched");
    assert_eq!((m.scale(0, 42, 0), m.scale(0, 43, 2), m.scale(1, 0, 1)), (3, 3, 3), "scales set");
    assert_eq!((r.set.len(), r.locked.len(), r.failed.len(), r.bad.len()), (3, 1, 0, 0));
    let s = r.summary();
    assert!(s.contains("C#/Db Natural Minor: set 3") && s.contains("Ch 44 (slot 3) -> Db") && s.contains("skipped 1 locked (Ch 45)"), "{s}");

    // natural key + flats default, key only: the scale stays
    m.tune(0, 42, 0, 13, 3, true);
    let found = discover(&mut m, &default_ranges());
    let bb = intent(Some(10), None);
    apply(&mut m, &found, &bb, Spelling::Flat);
    assert_eq!((m.key(0, 42, 0), m.scale(0, 42, 0)), (15, 3), "A -> Bb with flats, scale kept");

    // already there: no write
    let found = discover(&mut m, &default_ranges());
    let before = m.sets;
    let r = apply(&mut m, &found, &bb, Spelling::Flat);
    assert!(m.sets == before && r.set.is_empty() && !r.unchanged.is_empty() && r.summary().contains("already there"), "{}", r.summary());

    // a Tune whose parameters moved: skipped, never written
    m.slots.get_mut(&(0, 42, 0)).unwrap().text_override.insert(PARAM_KEY, "15.0".into());
    let found = discover(&mut m, &default_ranges());
    assert!(!found[0].layout_ok && found[0].why.contains("param 40"), "{}", found[0].why);
    let before = m.sets;
    let r = apply(&mut m, &found, &intent(Some(0), None), Spelling::Sharp);
    assert_eq!(r.bad.len(), 1);
    assert_eq!(m.key(0, 42, 0), 15, "bad layout skipped");
    assert_eq!(m.sets - before, 2, "the others still set");
    m.slots.get_mut(&(0, 42, 0)).unwrap().text_override.clear();

    // LV1 accepts the set but the value doesn't change: reported as FAILED
    m.refuse.insert((0, 43, 2, PARAM_KEY));
    let found = discover(&mut m, &default_ranges());
    let g = intent(Some(7), None);
    let r = apply(&mut m, &found, &g, Spelling::Sharp);
    assert!(r.failed.len() == 1 && r.summary().contains("FAILED 1 (Ch 44 (slot 3): key reads"), "{}", r.summary());
    assert_eq!(r.brief(), "set 2, 1 locked, 1 FAILED");
    assert!(r.problem());

    // none at all
    let mut empty = FakeMixer::default();
    let found = discover(&mut empty, &default_ranges());
    let r = apply(&mut empty, &found, &g, Spelling::Sharp);
    assert!(r.summary().contains("no Tune RT found") && r.brief() == "no Tune RT found" && r.problem());
    assert!(empty.gets >= 160 * 8, "every slot of every track was asked");
}

#[test]
fn bypass() {
    let mut m = FakeMixer::default();
    m.names.insert((0, 42), "Vox 1".into());
    m.tune(0, 42, 0, 13, 3, true); // Ch 43: A Natural Minor
    m.tune(0, 43, 2, 5, 2, true); // Ch 44 slot 3
    m.tune(0, 44, 0, 8, 2, false); // Ch 45: Lock
    let log = Arc::new(LogRing::default());
    let e = Engine::new(log.clone());
    e.configure(&Settings::default());
    let send = |msg: [u8; 3], t: u64| e.on_midi("RTP iPad", &msg, t);
    let last = |log: &LogRing| log.snapshot().last().unwrap().text.clone();

    send(cc(16, 23, 127), 1000);
    e.tick(&mut m, 1030);
    assert_eq!((m.bypass(0, 42, 0), m.bypass(0, 43, 2)), (1.0, 1.0), "both on Rcv bypassed");
    assert_eq!(m.bypass(0, 44, 0), 0.0, "the Lock Tune untouched");
    assert_eq!((m.key(0, 42, 0), m.scale(0, 42, 0)), (13, 3), "key and scale kept");
    assert_eq!(last(&log), "Bypass on: set 2 (Ch 43 Vox 1, Ch 44 (slot 3)), skipped 1 locked (Ch 45)");
    assert!(log.snapshot().iter().any(|l| l.text == "RTP iPad CC 23 = 127 (bypass on) ch 16"));
    let st = e.status();
    assert_eq!((st.bypassed, st.last.label.as_str(), st.last.brief.as_str()), (2, "Bypass on", "set 2, 1 locked"));
    assert_eq!(e.tunes().iter().map(|t| t.bypassed).collect::<Vec<_>>(), [Some(true), Some(true), Some(false)], "the window sees it");

    // again: nothing to write
    let before = m.sets;
    send(cc(16, 23, 100), 2000);
    e.tick(&mut m, 2030);
    assert_eq!(m.sets, before);
    assert!(last(&log).starts_with("Bypass on: set 0, already there 2"), "{}", last(&log));

    // a song's cue: back in and a new key, one pass
    send(cc(16, 23, 0), 3000);
    send(note(16, 62, 100), 3002);
    e.tick(&mut m, 3040);
    assert_eq!((m.bypass(0, 42, 0), m.bypass(0, 43, 2), m.key(0, 42, 0)), (0.0, 0.0, 3), "in again, on D");
    assert!(last(&log).starts_with("D, Bypass off: set 2"), "{}", last(&log));
    assert_eq!(e.status().bypassed, 0);

    // LV1 takes the bypass but it doesn't land: FAILED, the key still set
    m.refuse_bypass.insert((0, 43, 2));
    send(cc(16, 23, 127), 4000);
    send(note(16, 57, 100), 4001);
    e.tick(&mut m, 4040);
    assert!(last(&log).contains("FAILED 1 (Ch 44 (slot 3): bypass reads off)"), "{}", last(&log));
    assert_eq!((m.key(0, 43, 2), m.bypass(0, 42, 0)), (13, 1.0), "the key landed anyway, Ch 43 bypassed");
    m.refuse_bypass.clear();

    // an LV1 that doesn't answer a slot's bypass: never written, the key still set
    m.slots.get_mut(&(0, 43, 2)).unwrap().bypass = -1.0;
    let found = discover(&mut m, &default_ranges());
    assert_eq!(found[1].bypassed, None);
    let before = m.sets;
    let r = apply(&mut m, &found, &Intent { pitch_class: Some(7), bypass: Some(false), ..Default::default() }, Spelling::Sharp);
    assert!(r.summary().contains("FAILED 1 (Ch 44 (slot 3): its bypass can't be read)"), "{}", r.summary());
    assert_eq!((m.key(0, 43, 2), m.bypass(0, 43, 2)), (10, -1.0), "key set, bypass left alone");
    assert_eq!(m.sets - before, 3, "Ch 43: key and bypass; Ch 44: the key only");

    // a scale CC of 23 is the scale, not a bypass
    e.configure(&Settings { scale_cc: 23, ..Default::default() });
    send(cc(16, 23, 2), 6000);
    e.tick(&mut m, 6040);
    assert!(last(&log).starts_with("Major: set"), "{}", last(&log));
}

#[test]
fn channel_bypass() {
    let mut m = FakeMixer::default();
    m.names.insert((0, 42), "Vox 1".into());
    m.tune(0, 42, 0, 13, 3, true); // Ch 43: A Natural Minor
    m.tune(0, 43, 2, 5, 2, true); // Ch 44 slot 3
    m.tune(0, 44, 0, 8, 2, false); // Ch 45: Lock
    m.tune_code(1, 0, 1, 1, 2, true, "LVLS"); // Gp 1 slot 2
    let log = Arc::new(LogRing::default());
    let e = Engine::new(log.clone());
    e.configure(&Settings::default());
    let send = |msg: [u8; 3], t: u64| e.on_midi("RTP iPad", &msg, t);
    let last = |log: &LogRing| log.snapshot().last().map(|l| (l.level, l.text.clone())).unwrap();
    let bypasses = |m: &FakeMixer| [m.bypass(0, 42, 0), m.bypass(0, 43, 2), m.bypass(0, 44, 0), m.bypass(1, 0, 1)];

    // CC 24 = 44: only the Tune on Ch 44; the others are not part of the change at all.
    send(cc(16, 24, 44), 1000);
    e.tick(&mut m, 1030);
    assert_eq!(bypasses(&m), [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(last(&log), (Level::Ok, "Bypass on Ch 44: set 1 (Ch 44 (slot 3))".to_string()));
    assert!(log.snapshot().iter().any(|l| l.text == "RTP iPad CC 24 = 44 (bypass on Ch 44) ch 16"));
    let st = e.status();
    assert_eq!((st.bypassed, st.last.label.as_str(), st.last.brief.as_str()), (1, "Bypass on Ch 44", "set 1"));

    // A Tune on Lock stays as it is, even named.
    send(cc(16, 24, 45), 2000);
    e.tick(&mut m, 2030);
    assert_eq!(bypasses(&m), [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(last(&log).1, "Bypass on Ch 45: set 0, skipped 1 locked (Ch 45)");

    // A channel without a Tune, and Ch 1 is not Gp 1.
    send(cc(16, 24, 50), 3000);
    e.tick(&mut m, 3030);
    assert_eq!(last(&log), (Level::Warn, "Bypass on Ch 50: no Tune RT on Ch 50".to_string()));
    send(cc(16, 24, 1), 3500);
    e.tick(&mut m, 3530);
    assert_eq!((last(&log).1.as_str(), m.bypass(1, 0, 1)), ("Bypass on Ch 1: no Tune RT on Ch 1", 0.0));

    // CC 23 = 127 with CC 25 = 43 in the same cue: every Tune bypassed but Ch 43's.
    let sets = m.sets;
    send(cc(16, 23, 127), 4000);
    send(cc(16, 25, 43), 4002);
    e.tick(&mut m, 4040);
    assert_eq!(bypasses(&m), [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(m.sets - sets, 1, "only Gp 1 written");
    assert_eq!(
        last(&log).1,
        "Bypass on, Bypass off Ch 43: set 1 (Gp 1 (slot 2)), already there 2 (Ch 43 Vox 1, Ch 44 (slot 3)), skipped 1 locked (Ch 45)"
    );

    // The next song's cue: a key for every Tune, Ch 44 back in, Gp 1 left bypassed.
    send(cc(16, 25, 44), 5000);
    send(note(16, 62, 100), 5001);
    e.tick(&mut m, 5040);
    assert_eq!(bypasses(&m), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!((m.key(0, 42, 0), m.key(0, 43, 2), m.key(1, 0, 1), m.key(0, 44, 0)), (3, 3, 3, 8), "D on every Rcv Tune, the Lock one kept");
    assert!(last(&log).1.starts_with("D, Bypass off Ch 44: set 3"), "{}", last(&log).1);
    assert_eq!(e.status().bypassed, 1);
}

#[test]
fn default_names() {
    assert!(is_default_name("Channel 76", 75) && is_default_name("", 3) && is_default_name("FX Return 2", 1));
    for (n, i) in [("Channel 76", 74), ("Vox 1", 0), ("76", 75), ("Kick 2", 0), ("Ch-1 1", 0)] {
        assert!(!is_default_name(n, i), "{n}");
    }
    let mut m = FakeMixer::default();
    m.names.insert((0, 75), "Channel 76".into());
    m.names.insert((0, 76), "Lead Vox".into());
    m.tune(0, 75, 0, 0, 2, true);
    m.tune(0, 76, 0, 0, 2, true);
    let found = discover(&mut m, &default_ranges());
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].where_.as_str(), found[0].name.as_str()), ("Ch 76", ""));
    assert_eq!(found[1].where_, "Ch 77 Lead Vox");
}

#[test]
fn engine_end_to_end() {
    let mut m = FakeMixer::default();
    m.names.insert((0, 42), "Vox 1".into());
    m.tune(0, 42, 0, 10, 1, true); // G Chromatic
    m.tune(0, 43, 0, 5, 2, true); // Eb Major
    let log = Arc::new(LogRing::default());
    let wakes = Arc::new(AtomicUsize::new(0));
    let mut e = Engine::new(log.clone());
    let w2 = wakes.clone();
    e.set_wake(move || {
        w2.fetch_add(1, Ordering::SeqCst);
    });
    e.configure(&Settings::default());
    assert_eq!(e.tick(&mut m, 100), None, "idle");

    let send = |e: &Engine, msg: [u8; 3], t: u64| e.on_midi("RTP Playback-Mac", &msg, t);
    send(&e, cc(16, 20, 3), 1000);
    send(&e, note(16, 57, 100), 1004);
    assert_eq!(wakes.load(Ordering::SeqCst), 2, "woken per message");
    assert_eq!(e.tick(&mut m, 1010), Some(20));
    assert_eq!(m.key(0, 42, 0), 10, "not yet");
    assert_eq!(e.tick(&mut m, 1030), None, "applied, idle");
    assert_eq!((m.key(0, 42, 0), m.scale(0, 42, 0), m.key(0, 43, 0)), (13, 3, 13), "both A Natural Minor");
    let lines = log.snapshot();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2].level, Level::Ok);
    assert!(lines[2].text.contains("A Natural Minor: set 2"), "{}", lines[2].text);
    assert!(lines[0].text.contains("RTP Playback-Mac CC 20 = 3"), "{}", lines[0].text);
    let st = e.status();
    assert!(st.tunes == 2 && st.last_midi_ms == 1004 && st.last_result.contains("set 2"));
    assert_eq!(st.changes, 1);
    assert_eq!((st.last.label.as_str(), st.last.source.as_str(), st.last.brief.as_str(), st.last.problem), ("A Natural Minor", "RTP Playback-Mac", "set 2", false));
    assert_eq!(e.tunes()[0].key, Some(13), "the window list shows the new key");

    // main and backup rig send the same cue: one change, both named
    e.on_midi("RTP Main", &note(16, 59, 100), 1500);
    e.on_midi("RTP Backup", &note(16, 59, 100), 1502);
    e.on_midi("RTP Main", &cc(16, 20, 3), 1503);
    e.tick(&mut m, 1540);
    let st = e.status();
    assert_eq!((st.changes, st.last.source.as_str(), st.last.label.as_str()), (2, "RTP Main + RTP Backup", "B Natural Minor"));
    assert_eq!(m.key(0, 42, 0), 16);
    send(&e, note(16, 57, 100), 1600);
    e.tick(&mut m, 1640);
    assert_eq!(e.status().last.source, "RTP Playback-Mac", "a new change has its own source");

    // a keyboard on another channel: one line, then quiet for 5 s
    let w0 = wakes.load(Ordering::SeqCst);
    send(&e, note(1, 60, 90), 2000);
    e.tick(&mut m, 2000);
    for i in 1..50u8 {
        send(&e, note(1, 60 + i % 12, 90), 2000 + i as u64);
    }
    assert_eq!(wakes.load(Ordering::SeqCst), w0 + 1, "no wake per ignored message within 5 s");
    e.tick(&mut m, 2100);
    let lines = log.snapshot();
    assert!(lines.last().unwrap().text.contains("ignored 1 message"), "{}", lines.last().unwrap().text);
    let n0 = lines.len();
    let wait = e.tick(&mut m, 2200).expect("ignored summary scheduled");
    assert!(wait > 0 && wait <= 5000, "{wait}");
    e.tick(&mut m, 7100);
    let lines = log.snapshot();
    assert_eq!(lines.len(), n0 + 1);
    assert!(lines.last().unwrap().text.contains("ignored 49 messages"), "{}", lines.last().unwrap().text);
    assert_eq!(m.key(0, 42, 0), 13, "keyboard changed nothing");

    // Apply now from the window
    e.apply_now(intent(Some(2), Some(2)), 9000);
    e.tick(&mut m, 9000);
    assert_eq!((m.key(0, 42, 0), m.scale(0, 42, 0)), (3, 2), "apply now");
    assert_eq!((e.status().last.source.as_str(), e.status().last.label.as_str()), ("Apply now", "D Major"));

    // scale CC out of range: logged as a warning, nothing changes
    send(&e, cc(16, 20, 40), 10000);
    assert_eq!(e.tick(&mut m, 10100), None);
    assert_eq!(m.scale(0, 42, 0), 2);
    assert!(log.snapshot().iter().any(|l| l.level == Level::Warn && l.text.contains("CC 20 = 40")));

    // scan request
    m.tune(0, 50, 0, 0, 1, true);
    e.request_scan();
    e.tick(&mut m, 11000);
    assert_eq!((e.tunes().len(), e.status().tunes), (3, 3), "rescan finds a new Tune");
}

/// CC 21 sets LV1's tempo (provisional mapping): no Tune pass, the result read back.
#[test]
fn tempo_by_cc() {
    let mut m = FakeMixer { tempo: Some(120.0), ..Default::default() };
    m.tune(0, 42, 0, 10, 1, true);
    let log = Arc::new(LogRing::default());
    let e = Engine::new(log.clone());
    e.configure(&Settings::default());
    assert_eq!(e.tick(&mut m, 100), None);
    assert!(log.snapshot().is_empty(), "LV1's tempo at load is its default, not the session's: not logged");

    e.on_midi("RTP iPad", &cc(16, 22, 28), 1000);
    assert_eq!(e.tick(&mut m, 1000), None, "set at once: nothing pending");
    assert_eq!(m.tempo, Some(128.0));
    assert_eq!(m.sets, 0, "no Tune touched");
    let l = log.snapshot();
    assert_eq!(l[0].text, "RTP iPad CC 22 = 28 (128 BPM) ch 16");
    assert_eq!((l[1].level, l[1].text.as_str()), (Level::Ok, "Tempo 128 BPM (was 120) (RTP iPad)"));
    assert_eq!(e.status().changes, 0, "the Tunes banner is not a tempo's");
    let st = e.status();
    let set = st.tempo_set.clone().unwrap();
    assert_eq!((st.tempo, set.bpm, set.source.as_str(), set.ok), (Some(128.0), 128.0, "RTP iPad", true), "the window's Tempo tile");

    // a key cue with a tempo: both, one Tune pass
    e.on_midi("RTP iPad", &cc(16, 21, 92), 2000);
    e.on_midi("RTP iPad", &note(16, 57, 100), 2001);
    e.tick(&mut m, 2001);
    e.tick(&mut m, 2031);
    assert_eq!((m.tempo, m.key(0, 42, 0)), (Some(92.0), 13));

    e.on_midi("RTP iPad", &cc(16, 21, 92), 3000);
    e.tick(&mut m, 3000);
    assert!(log.snapshot().last().unwrap().text.contains("Tempo 92 BPM: already there"));

    m.tempo_stuck = true;
    e.on_midi("RTP iPad", &cc(16, 21, 60), 4000);
    e.tick(&mut m, 4000);
    let last = log.snapshot().last().unwrap().clone();
    assert_eq!((last.level, last.text.as_str()), (Level::Warn, "Tempo 60 BPM did not land: LV1 took the call, reads 92 BPM"));
    let st = e.status();
    assert_eq!((st.tempo, st.tempo_set.map(|t| (t.bpm, t.ok))), (Some(92.0), Some((60.0, false))));
}

/// The window shows LV1's tempo even when it changes in LV1 (tap tempo, a scene): read
/// about once a second.
#[test]
fn the_window_sees_lv1s_own_tempo() {
    let mut m = FakeMixer { tempo: Some(120.0), ..Default::default() };
    let e = Engine::new(Arc::new(LogRing::default()));
    e.tick(&mut m, 100);
    assert_eq!((e.status().tempo, e.status().tempo_set), (Some(120.0), None));
    m.tempo = Some(97.0);
    e.tick(&mut m, 600);
    assert_eq!(e.status().tempo, Some(120.0), "not before a second");
    e.tick(&mut m, 1100);
    assert_eq!(e.status().tempo, Some(97.0));
    m.tempo = None;
    e.tick(&mut m, 2100);
    assert_eq!(e.status().tempo, None, "can't be read");
}

#[test]
fn a_refused_tempo_says_so() {
    let mut m = FakeMixer::default();
    let log = Arc::new(LogRing::default());
    let e = Engine::new(log.clone());
    e.on_midi("MIDI A", &cc(16, 21, 60), 200);
    e.tick(&mut m, 200);
    assert!(log.snapshot().last().unwrap().text.contains("refused the call, reads nothing"));
}

/// MIDI clock from the playback rig sets LV1's tempo once it settles (timed on the sender's
/// stamps), quietly: no MIDI line per tick, no Tune pass; a CC holds until the clock moves.
#[test]
fn tempo_follows_midi_clock() {
    let mut m = FakeMixer { tempo: Some(120.0), ..Default::default() };
    m.tune(0, 42, 0, 10, 1, true);
    let log = Arc::new(LogRing::default());
    let e = Engine::new(log.clone());
    e.configure(&Settings::default());
    let clock = |e: &Engine, m: &mut FakeMixer, bpm: f64, beats: usize, t0: u64| -> u64 {
        let tick = 60e6 / (bpm * 24.0);
        let mut t = t0;
        for i in 0..beats * 24 {
            t = t0 + (i as f64 * tick) as u64;
            let late = (i as u64 * 7919) % 25_000; // Wi-Fi
            e.on_midi_at("RTP Mac", &[0xF8], t + late, Some(t));
            e.tick(m, (t + late) / 1000);
        }
        t
    };
    e.on_midi_at("RTP Mac", &[0xFA], 1_000_000, Some(1_000_000));
    let t = clock(&e, &mut m, 128.0, 8, 1_000_000);
    assert_eq!(m.tempo, Some(128.0));
    let l = log.snapshot();
    assert_eq!(l.len(), 1, "one line, not one per tick: {l:?}");
    assert_eq!((l[0].level, l[0].text.as_str()), (Level::Ok, "Tempo 128 BPM (was 120) (RTP Mac clock)"));
    assert_eq!((m.sets, e.status().last_midi_ms), (0, 0), "no Tune touched; clock is not a cue");

    // a CC tempo holds while the clock keeps its tempo...
    e.on_midi("RTP Mac", &cc(16, 22, 24), t / 1000);
    e.tick(&mut m, t / 1000);
    assert_eq!(m.tempo, Some(124.0));
    let t = clock(&e, &mut m, 128.0, 8, t + 19_531);
    assert_eq!(m.tempo, Some(124.0), "the clock did not change: the CC holds");
    // ...until the clock's tempo changes
    clock(&e, &mut m, 140.0, 8, t + 17_857);
    assert_eq!(m.tempo, Some(140.0));
    assert!(log.snapshot().last().unwrap().text.ends_with("(RTP Mac clock)"));
}
