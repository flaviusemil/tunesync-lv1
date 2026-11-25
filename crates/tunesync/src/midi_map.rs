//! What a MIDI message from the tracks rig asks for, and how messages that arrive
//! together become one change.
//!
//! ```text
//!   Note On (velocity > 0) on the channel   key = the note's pitch class
//!   CC <scale_cc> on the channel, 0..10     scale = that Tune scale number
//!   CC 21 on the channel, 40..127           LV1's tempo = value BPM
//!   CC 22 on the channel, 0..127            LV1's tempo = 100 + value BPM
//!   CC 23 on the channel, 64..127 / 0..63   bypass the Tunes / back in
//!   CC 24 / CC 25 on the channel, 1..127    bypass the Tunes on that Ch / back in
//!   MIDI clock (any channel, any source)    LV1's tempo follows it (crate::clock)
//!   anything else                           ignored (Note Off, other channels, ...)
//! ```
use crate::tune::{pitch_class_name, scale_name, NUM_SCALES};

/// The CCs that set LV1's tempo exactly, on the configured channel: one message per song,
/// like the key. The value is the BPM as typed in the playback app, no sums: CC 21 = the BPM
/// (40..127; LV1's tempo starts at 40), CC 22 = the BPM - 100 for faster songs (100..227:
/// 128 BPM is CC 22 = 28). MIDI clock is followed as well ([`crate::clock`]); a CC tempo
/// holds until the clock's tempo changes. A `scale_cc` set to the same number wins.
pub const TEMPO_CC: u8 = 21;
pub const TEMPO_HIGH_CC: u8 = 22;

/// The CC that bypasses every Tune on Rcv (64..127) or puts it back in (0..63), on the
/// configured channel: for songs sung without Tune. A `scale_cc` set to 23 wins.
pub const BYPASS_CC: u8 = 23;

/// The CCs that bypass (24) or put back in (25) the Tunes of one channel, on the configured
/// channel: the value is the channel's number as LV1 shows it (CC 24 = 43: the Tune on
/// Ch 43), 1..127. Several in one cue address several channels. A `scale_cc` set to the
/// same number wins.
pub const CH_BYPASS_CC: u8 = 24;
pub const CH_BACK_IN_CC: u8 = 25;

/// What a [`BYPASS_CC`] value asks for: true = bypass.
pub fn bypass_of(value: u8) -> bool {
    value >= 64
}

/// "Bypass on" / "Bypass off": a bypass for the log and the window.
pub fn bypass_label(on: bool) -> &'static str {
    if on {
        "Bypass on"
    } else {
        "Bypass off"
    }
}

/// The BPM a tempo CC asks for, `None` when it is not one or the value is below LV1's 40.
pub fn tempo_bpm(cc: u8, value: u8) -> Option<u8> {
    match cc {
        TEMPO_CC => (value >= crate::clock::MIN_BPM as u8).then_some(value),
        TEMPO_HIGH_CC => Some(100 + value),
        _ => None,
    }
}

/// "128", "128.5": a tempo for the log.
pub fn bpm_text(bpm: f64) -> String {
    if (bpm - bpm.round()).abs() < 0.05 {
        format!("{:.0}", bpm)
    } else {
        format!("{:.1}", bpm)
    }
}

/// What one change asks for; `None` = leave as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Intent {
    /// 0 = C .. 11 = B
    pub pitch_class: Option<u8>,
    /// 0..10, Tune's own scale numbers
    pub scale: Option<u8>,
    /// true = bypass the Tunes, false = put them back in
    pub bypass: Option<bool>,
    /// The channels (bit n = Ch n, 1..127) whose Tunes to bypass ([`CH_BYPASS_CC`]) or put
    /// back in ([`CH_BACK_IN_CC`]); for those channels this wins over `bypass`. Never both.
    pub ch_bypass: u128,
    pub ch_back_in: u128,
}

fn bit(ch: u32) -> u128 {
    if (1..=127).contains(&ch) {
        1 << ch
    } else {
        0
    }
}

// "Ch 43, Ch 44": the channels of a mask.
fn channels(mask: u128) -> String {
    (1..=127u32).filter(|&c| mask & bit(c) != 0).map(|c| format!("Ch {c}")).collect::<Vec<_>>().join(", ")
}

impl Intent {
    /// What this change asks of the Tunes on Ch `ch` (1..127): its own word, else `bypass`.
    pub fn channel_bypass(&self, ch: u32) -> Option<bool> {
        if self.ch_bypass & bit(ch) != 0 {
            Some(true)
        } else if self.ch_back_in & bit(ch) != 0 {
            Some(false)
        } else {
            self.bypass
        }
    }

    /// Bypass (`on`) or put back in the Tunes on Ch `ch`, over anything said for it before.
    pub fn set_channel_bypass(&mut self, ch: u32, on: bool) {
        let b = bit(ch);
        let (add, drop) = if on { (&mut self.ch_bypass, &mut self.ch_back_in) } else { (&mut self.ch_back_in, &mut self.ch_bypass) };
        *add |= b;
        *drop &= !b;
    }

    /// Bypass or put back in every Tune: what was said for single channels is dropped.
    pub fn set_bypass(&mut self, on: bool) {
        self.bypass = Some(on);
        self.ch_bypass = 0;
        self.ch_back_in = 0;
    }

    /// Whether this change is for only some channels' Tunes (CC 24/25 alone): the others
    /// are not part of it.
    pub fn channels_only(&self) -> bool {
        self.pitch_class.is_none() && self.scale.is_none() && self.bypass.is_none() && (self.ch_bypass | self.ch_back_in) != 0
    }

    /// "Ch 43, Ch 44": the channels this change names on their own.
    pub fn channel_list(&self) -> String {
        channels(self.ch_bypass | self.ch_back_in)
    }

    pub fn is_empty(&self) -> bool {
        self.pitch_class.is_none() && self.scale.is_none() && self.bypass.is_none() && self.ch_bypass == 0 && self.ch_back_in == 0
    }
    /// "A Natural Minor", "C#/Db" (key only), "Major" (scale only), "Bypass on",
    /// "A Major, Bypass off", "Bypass on Ch 43, Ch 44", "D, Bypass off, Bypass on Ch 43".
    pub fn label(&self) -> String {
        let mut s = self.pitch_class.map(pitch_class_name).unwrap_or_default();
        if let Some(n) = self.scale.and_then(scale_name) {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(n);
        }
        let parts = [
            self.bypass.map(|b| bypass_label(b).to_string()),
            (self.ch_bypass != 0).then(|| format!("{} {}", bypass_label(true), channels(self.ch_bypass))),
            (self.ch_back_in != 0).then(|| format!("{} {}", bypass_label(false), channels(self.ch_back_in))),
        ];
        for p in parts.into_iter().flatten() {
            if !s.is_empty() {
                s.push_str(", ");
            }
            s.push_str(&p);
        }
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Ignored,
    Key,
    Scale,
    /// [`TEMPO_CC`] / [`TEMPO_HIGH_CC`]: `value` is the BPM ([`tempo_bpm`]).
    Tempo,
    /// [`BYPASS_CC`]: `value` is 1 = bypass, 0 = back in.
    Bypass,
    /// [`CH_BYPASS_CC`] / [`CH_BACK_IN_CC`]: `value` is the channel, 1..127.
    ChBypassOn,
    ChBypassOff,
    OutOfRange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interpreted {
    pub kind: MsgKind,
    /// The pitch class for Key, the scale for Scale, the BPM for Tempo, 1/0 for Bypass, the
    /// channel for ChBypassOn/Off, the raw value for OutOfRange.
    pub value: u8,
    /// The message for the log, e.g. "Note On 57 (A) vel 100 ch 16"; empty for system
    /// messages (clock, MTC, SysEx), which are never logged.
    pub text: String,
}

impl Interpreted {
    fn ignored(text: String) -> Self {
        Interpreted { kind: MsgKind::Ignored, value: 0, text }
    }
}

// A channel message for the log when it is ignored ("Program Change 5 ch 1").
fn describe(msg: &[u8]) -> String {
    const TYPES: [&str; 8] = ["Note Off", "Note On", "Poly Pressure", "CC", "Program Change", "Channel Pressure", "Pitch Bend", ""];
    let mut s = TYPES[((msg[0] >> 4) & 7) as usize].to_string();
    for b in msg.iter().skip(1).take(2) {
        s.push_str(&format!(" {b}"));
    }
    format!("{s} ch {}", (msg[0] & 0x0F) + 1)
}

/// One whole MIDI message (status byte first, running status already expanded).
/// `channel`: 1..16, or 0 = any (Omni). `scale_cc`: 0..119.
pub fn interpret(msg: &[u8], channel: u8, scale_cc: u8) -> Interpreted {
    if msg.is_empty() || msg[0] < 0x80 || msg[0] >= 0xF0 {
        return Interpreted::ignored(String::new()); // system messages: not even logged
    }
    let text = describe(msg);
    let (kind, ch) = (msg[0] & 0xF0, (msg[0] & 0x0F) + 1);
    // The Note Off that ends a cue's note (or Note On velocity 0) on our channel is part of
    // the cue: not a change, and not worth an "ignored" line either (rig, 2026-11-23).
    let on_ours = channel == 0 || ch == channel;
    if on_ours && msg.len() >= 3 && (kind == 0x80 || (kind == 0x90 && msg[2] == 0)) {
        return Interpreted::ignored(String::new());
    }
    if msg.len() < 3 || msg[1] > 0x7F || msg[2] > 0x7F || (kind != 0x90 && kind != 0xB0) || (channel != 0 && ch != channel) {
        return Interpreted::ignored(text);
    }
    if kind == 0x90 {
        if msg[2] == 0 {
            return Interpreted::ignored(text); // Note On vel 0 = Note Off
        }
        let pc = msg[1] % 12;
        return Interpreted {
            kind: MsgKind::Key,
            value: pc,
            text: format!("Note On {} ({}) vel {} ch {ch}", msg[1], pitch_class_name(pc), msg[2]),
        };
    }
    if (msg[1] == TEMPO_CC || msg[1] == TEMPO_HIGH_CC) && msg[1] != scale_cc {
        return match tempo_bpm(msg[1], msg[2]) {
            Some(b) => Interpreted { kind: MsgKind::Tempo, value: b, text: format!("CC {} = {} ({b} BPM) ch {ch}", msg[1], msg[2]) },
            None => Interpreted {
                kind: MsgKind::OutOfRange,
                value: msg[2],
                text: format!("CC {} = {} ch {ch} ignored: LV1's tempo starts at 40 BPM", msg[1], msg[2]),
            },
        };
    }
    if msg[1] == BYPASS_CC && msg[1] != scale_cc {
        let on = bypass_of(msg[2]);
        return Interpreted {
            kind: MsgKind::Bypass,
            value: on as u8,
            text: format!("CC {} = {} ({}) ch {ch}", msg[1], msg[2], bypass_label(on).to_lowercase()),
        };
    }
    if (msg[1] == CH_BYPASS_CC || msg[1] == CH_BACK_IN_CC) && msg[1] != scale_cc {
        let on = msg[1] == CH_BYPASS_CC;
        if msg[2] == 0 {
            return Interpreted { kind: MsgKind::OutOfRange, value: 0, text: format!("CC {} = 0 ch {ch} ignored: channels are 1-127", msg[1]) };
        }
        return Interpreted {
            kind: if on { MsgKind::ChBypassOn } else { MsgKind::ChBypassOff },
            value: msg[2],
            text: format!("CC {} = {} ({} Ch {}) ch {ch}", msg[1], msg[2], bypass_label(on).to_lowercase(), msg[2]),
        };
    }
    if msg[1] != scale_cc {
        return Interpreted::ignored(text);
    }
    match scale_name(msg[2]) {
        Some(n) => Interpreted { kind: MsgKind::Scale, value: msg[2], text: format!("CC {} = {} ({n}) ch {ch}", msg[1], msg[2]) },
        None => Interpreted {
            kind: MsgKind::OutOfRange,
            value: msg[2],
            text: format!("CC {} = {} ch {ch} ignored: Tune's scales are 0-{}", msg[1], msg[2], NUM_SCALES - 1),
        },
    }
}

/// Messages within [`Coalescer::WINDOW_MS`] of the first one are one change: a clip that
/// sends the scale CC, the key note and the bypass CC together gives one pass over the
/// Tunes. The last key, scale and bypass in the window win; a CC 23 drops what came before
/// it for single channels (CC 24/25), one that comes after it holds for its channel.
#[derive(Debug, Default)]
pub struct Coalescer {
    cur: Intent,
    due_at: u64,
}

impl Coalescer {
    pub const WINDOW_MS: u64 = 30;

    pub fn add(&mut self, m: &Interpreted, now_ms: u64) {
        if !matches!(m.kind, MsgKind::Key | MsgKind::Scale | MsgKind::Bypass | MsgKind::ChBypassOn | MsgKind::ChBypassOff) {
            return;
        }
        if self.cur.is_empty() {
            self.due_at = now_ms + Self::WINDOW_MS;
        }
        match m.kind {
            MsgKind::Key => self.cur.pitch_class = Some(m.value),
            MsgKind::Scale => self.cur.scale = Some(m.value),
            MsgKind::Bypass => self.cur.set_bypass(m.value != 0),
            _ => self.cur.set_channel_bypass(u32::from(m.value), m.kind == MsgKind::ChBypassOn),
        }
    }

    /// Apply now from the settings window: due at once, merged with anything pending.
    pub fn add_now(&mut self, i: &Intent, now_ms: u64) {
        if i.pitch_class.is_some() {
            self.cur.pitch_class = i.pitch_class;
        }
        if i.scale.is_some() {
            self.cur.scale = i.scale;
        }
        if let Some(b) = i.bypass {
            self.cur.set_bypass(b);
        }
        if !self.cur.is_empty() {
            self.due_at = now_ms;
        }
    }

    pub fn pending(&self) -> bool {
        !self.cur.is_empty()
    }

    /// Milliseconds until the pending change is due (0 = now), `None` when nothing is pending.
    pub fn due_in(&self, now_ms: u64) -> Option<u64> {
        if self.cur.is_empty() {
            None
        } else {
            Some(self.due_at.saturating_sub(now_ms))
        }
    }

    pub fn take(&mut self) -> Intent {
        std::mem::take(&mut self.cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(ch: u8, n: u8, vel: u8) -> Vec<u8> {
        vec![0x90 | (ch - 1), n, vel]
    }
    fn cc(ch: u8, c: u8, v: u8) -> Vec<u8> {
        vec![0xB0 | (ch - 1), c, v]
    }
    fn i(m: &[u8]) -> Interpreted {
        interpret(m, 16, 20)
    }

    #[test]
    fn interpretation() {
        let m = i(&note(16, 57, 100));
        assert_eq!(m.kind, MsgKind::Key);
        assert_eq!(m.value, 9);
        assert!(m.text.contains("Note On 57 (A)"), "{}", m.text);
        assert_eq!(i(&note(16, 61, 1)).value, 1, "C# any octave");
        assert_eq!(i(&note(16, 57, 0)).kind, MsgKind::Ignored, "vel 0 = note off");
        assert_eq!(i(&[0x8F, 57, 64]).kind, MsgKind::Ignored, "note off");
        assert!(i(&note(16, 57, 0)).text.is_empty() && i(&[0x8F, 57, 64]).text.is_empty(), "a cue's own Note Off is not logged");
        assert!(!i(&[0x80, 57, 64]).text.is_empty(), "a Note Off on another channel is (a keyboard)");
        let other = i(&note(15, 57, 100));
        assert_eq!(other.kind, MsgKind::Ignored);
        assert!(other.text.contains("ch 15"));
        assert_eq!(interpret(&note(3, 57, 100), 0, 20).kind, MsgKind::Key, "omni");
        let m = i(&cc(16, 20, 3));
        assert_eq!(m.kind, MsgKind::Scale);
        assert_eq!(m.value, 3);
        assert!(m.text.contains("Natural Minor"));
        assert_eq!(i(&cc(16, 20, 14)).kind, MsgKind::OutOfRange);
        assert_eq!(i(&cc(16, 26, 3)).kind, MsgKind::Ignored);
        let b = i(&cc(16, 23, 127));
        assert_eq!((b.kind, b.value, b.text.as_str()), (MsgKind::Bypass, 1, "CC 23 = 127 (bypass on) ch 16"));
        let b = i(&cc(16, 23, 0));
        assert_eq!((b.kind, b.value, b.text.as_str()), (MsgKind::Bypass, 0, "CC 23 = 0 (bypass off) ch 16"));
        assert_eq!((i(&cc(16, 23, 63)).value, i(&cc(16, 23, 64)).value), (0, 1), "64 and up bypasses");
        assert_eq!(i(&cc(15, 23, 127)).kind, MsgKind::Ignored, "bypass is on our channel only");
        assert_eq!(interpret(&cc(16, 23, 3), 16, 23).kind, MsgKind::Scale, "a scale CC of 23 wins");
        let b = i(&cc(16, 24, 43));
        assert_eq!((b.kind, b.value, b.text.as_str()), (MsgKind::ChBypassOn, 43, "CC 24 = 43 (bypass on Ch 43) ch 16"));
        let b = i(&cc(16, 25, 127));
        assert_eq!((b.kind, b.value, b.text.as_str()), (MsgKind::ChBypassOff, 127, "CC 25 = 127 (bypass off Ch 127) ch 16"));
        let z = i(&cc(16, 24, 0));
        assert_eq!((z.kind, z.text.as_str()), (MsgKind::OutOfRange, "CC 24 = 0 ch 16 ignored: channels are 1-127"));
        assert_eq!(i(&cc(15, 24, 43)).kind, MsgKind::Ignored, "a channel's bypass is on our channel only");
        assert_eq!(interpret(&cc(16, 25, 3), 16, 25).kind, MsgKind::Scale, "a scale CC of 25 wins");
        let t = i(&cc(16, 21, 56));
        assert_eq!((t.kind, t.value, t.text.as_str()), (MsgKind::Tempo, 56, "CC 21 = 56 (56 BPM) ch 16"), "a slow ballad");
        let t = i(&cc(16, 22, 28));
        assert_eq!((t.kind, t.value, t.text.as_str()), (MsgKind::Tempo, 128, "CC 22 = 28 (128 BPM) ch 16"));
        let slow = i(&cc(16, 21, 30));
        assert_eq!(slow.kind, MsgKind::OutOfRange);
        assert!(slow.text.ends_with("ignored: LV1's tempo starts at 40 BPM"), "{}", slow.text);
        assert_eq!(i(&cc(15, 21, 68)).kind, MsgKind::Ignored, "tempo is on our channel only");
        assert_eq!(interpret(&cc(16, 21, 3), 16, 21).kind, MsgKind::Scale, "a scale CC of 21 wins");
        assert_eq!((tempo_bpm(21, 40), tempo_bpm(21, 127), tempo_bpm(21, 39)), (Some(40), Some(127), None));
        assert_eq!((tempo_bpm(22, 0), tempo_bpm(22, 127), tempo_bpm(20, 5)), (Some(100), Some(227), None));
        assert_eq!((bpm_text(128.0), bpm_text(127.96), bpm_text(92.5)), ("128".into(), "128".into(), "92.5".into()));
        assert_eq!(interpret(&cc(16, 7, 3), 16, 7).kind, MsgKind::Scale, "configurable cc");
        assert_eq!(i(&[0x9F, 57]).kind, MsgKind::Ignored, "truncated");
        assert!(i(&[0xF8]).text.is_empty() && i(&[0xF1, 0x20]).text.is_empty(), "clock and MTC are silent");
        let pc = i(&[0xCF, 5]);
        assert_eq!(pc.kind, MsgKind::Ignored);
        assert!(pc.text.contains("Program Change 5"));
    }

    #[test]
    fn coalescing() {
        let mut c = Coalescer::default();
        assert_eq!(c.due_in(0), None);
        c.add(&i(&cc(16, 20, 3)), 1000);
        c.add(&i(&note(16, 57, 100)), 1005);
        assert_eq!(c.due_in(1010), Some(20), "window from the first message");
        assert_eq!(c.due_in(1030), Some(0));
        let t = c.take();
        assert_eq!((t.pitch_class, t.scale), (Some(9), Some(3)));
        assert!(!c.pending());
        c.add(&i(&note(16, 60, 100)), 2000);
        c.add(&i(&note(16, 62, 100)), 2010);
        assert_eq!(c.take().pitch_class, Some(2), "last key wins");
        c.add(&i(&cc(16, 21, 3)), 3000);
        assert!(!c.pending(), "ignored messages are not a change");
        c.add(&i(&note(16, 60, 100)), 4000);
        c.add_now(&Intent { scale: Some(2), ..Default::default() }, 4001);
        assert_eq!(c.due_in(4001), Some(0), "apply now is due at once");
        let t = c.take();
        assert_eq!((t.pitch_class, t.scale), (Some(0), Some(2)), "apply now merges");
        c.add(&i(&cc(16, 23, 127)), 5000);
        c.add(&i(&note(16, 57, 100)), 5005);
        c.add(&i(&cc(16, 23, 0)), 5010);
        let t = c.take();
        assert_eq!((t.pitch_class, t.bypass), (Some(9), Some(false)), "bypass coalesces with the key, the last one wins");

        // One channel's Tunes: several in one window, the last word per channel wins.
        c.add(&i(&cc(16, 24, 43)), 6000);
        c.add(&i(&cc(16, 24, 44)), 6001);
        c.add(&i(&cc(16, 25, 43)), 6002);
        let t = c.take();
        assert_eq!((t.bypass, t.channel_bypass(44), t.channel_bypass(43), t.channel_bypass(45)), (None, Some(true), Some(false), None));
        // CC 23 after a channel's bypass: every Tune, the channel's word dropped.
        c.add(&i(&cc(16, 24, 43)), 7000);
        c.add(&i(&cc(16, 23, 0)), 7001);
        let t = c.take();
        assert_eq!((t.bypass, t.channel_bypass(43), t.ch_bypass), (Some(false), Some(false), 0), "Ch 43 follows CC 23 = 0");
        // A channel's bypass after CC 23: that channel differs from the rest.
        c.add(&i(&cc(16, 23, 127)), 8000);
        c.add(&i(&cc(16, 25, 43)), 8001);
        let t = c.take();
        assert_eq!((t.bypass, t.channel_bypass(43), t.channel_bypass(44)), (Some(true), Some(false), Some(true)));
        c.add(&i(&cc(16, 24, 0)), 9000);
        assert!(!c.pending(), "CC 24 = 0 is no change");
    }

    #[test]
    fn labels() {
        assert_eq!(Intent { pitch_class: Some(9), scale: Some(3), ..Default::default() }.label(), "A Natural Minor");
        assert_eq!(Intent { pitch_class: Some(1), ..Default::default() }.label(), "C#/Db");
        assert_eq!(Intent { scale: Some(2), ..Default::default() }.label(), "Major");
        assert_eq!(Intent { bypass: Some(true), ..Default::default() }.label(), "Bypass on");
        assert_eq!(Intent { pitch_class: Some(9), scale: Some(2), bypass: Some(false), ..Default::default() }.label(), "A Major, Bypass off");
        let mut c = Coalescer::default();
        for (cc_, v) in [(24, 44), (24, 43), (25, 45)] {
            c.add(&i(&cc(16, cc_, v)), 0);
        }
        assert_eq!(c.take().label(), "Bypass on Ch 43, Ch 44, Bypass off Ch 45");
        for (cc_, v) in [(23, 0), (24, 43)] {
            c.add(&i(&cc(16, cc_, v)), 0);
        }
        c.add(&i(&note(16, 62, 100)), 0);
        assert_eq!(c.take().label(), "D, Bypass off, Bypass on Ch 43");
    }
}
