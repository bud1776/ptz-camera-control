//! VISCA byte builders and reply parsing. Values come from MECHANICS.md.

pub const PAN_SPEED_MAX: u8 = 24;
pub const TILT_SPEED_MAX: u8 = 20;
pub const ZOOM_SPEED_MAX: u8 = 7;
pub const FOCUS_SPEED_MAX: u8 = 7;

pub const SHUTTER_LIST: [&str; 17] = [
    "1/30", "1/60", "1/90", "1/100", "1/125", "1/180", "1/250", "1/350", "1/500", "1/725",
    "1/1000", "1/1500", "1/2000", "1/3000", "1/4000", "1/6000", "1/10000",
];
pub const IRIS_LIST: [&str; 13] = [
    "Close", "F11.0", "F9.6", "F8.0", "F6.8", "F5.6", "F4.8", "F4.0", "F3.4", "F2.8", "F2.4",
    "F2.0", "F1.8",
];
/// Confirmed by the person on their cameras: brightness 0–17, image values 0–14.
pub const BRIGHT_MAX: u16 = 17;
pub const IMAGE_MAX: u16 = 14;

/// AE modes (label, VISCA code).
pub const AE_MODES: [(&str, u8); 5] = [
    ("Auto", 0x00),
    ("Manual", 0x03),
    ("Shutter Priority", 0x0A),
    ("Iris Priority", 0x0B),
    ("Brightness", 0x0D),
];
/// White balance modes (label, VISCA code).
pub const WB_MODES: [(&str, u8); 6] = [
    ("Auto", 0x00),
    ("Indoor", 0x01),
    ("Outdoor", 0x02),
    ("OnePush", 0x03),
    ("Manual (red/blue gain)", 0x05),
    ("Color Temperature (K)", 0x20),
];

fn nib4(v: u16) -> [u8; 4] {
    [
        ((v >> 12) & 0xF) as u8,
        ((v >> 8) & 0xF) as u8,
        ((v >> 4) & 0xF) as u8,
        (v & 0xF) as u8,
    ]
}

fn read_nib4(b: &[u8]) -> u16 {
    ((b[0] as u16 & 0xF) << 12)
        | ((b[1] as u16 & 0xF) << 8)
        | ((b[2] as u16 & 0xF) << 4)
        | (b[3] as u16 & 0xF)
}

/// dir: -1, 0, +1 for pan (left/right) and tilt (down/up).
pub fn pan_tilt_drive(pan_speed: u8, tilt_speed: u8, pan_dir: i8, tilt_dir: i8) -> Vec<u8> {
    let xx = match pan_dir {
        d if d < 0 => 0x01,
        d if d > 0 => 0x02,
        _ => 0x03,
    };
    let yy = match tilt_dir {
        d if d > 0 => 0x01,
        d if d < 0 => 0x02,
        _ => 0x03,
    };
    vec![
        0x81,
        0x01,
        0x06,
        0x01,
        pan_speed.clamp(1, PAN_SPEED_MAX),
        tilt_speed.clamp(1, TILT_SPEED_MAX),
        xx,
        yy,
        0xFF,
    ]
}

pub fn pan_tilt_stop() -> Vec<u8> {
    vec![0x81, 0x01, 0x06, 0x01, 0x05, 0x05, 0x03, 0x03, 0xFF]
}

pub fn home() -> Vec<u8> {
    vec![0x81, 0x01, 0x06, 0x04, 0xFF]
}

pub fn pan_tilt_absolute(pan_speed: u8, tilt_speed: u8, pan: i16, tilt: i16) -> Vec<u8> {
    let mut v = vec![0x81, 0x01, 0x06, 0x02, pan_speed.clamp(1, PAN_SPEED_MAX), tilt_speed.clamp(1, TILT_SPEED_MAX)];
    v.extend_from_slice(&nib4(pan as u16));
    v.extend_from_slice(&nib4(tilt as u16));
    v.push(0xFF);
    v
}

/// dir +1 = tele (in), -1 = wide (out), 0 = stop.
pub fn zoom_drive(dir: i8, speed: u8) -> Vec<u8> {
    let p = speed.min(ZOOM_SPEED_MAX);
    let b = match dir {
        d if d > 0 => 0x20 | p,
        d if d < 0 => 0x30 | p,
        _ => 0x00,
    };
    vec![0x81, 0x01, 0x04, 0x07, b, 0xFF]
}

pub fn zoom_direct(pos: u16) -> Vec<u8> {
    let mut v = vec![0x81, 0x01, 0x04, 0x47];
    v.extend_from_slice(&nib4(pos));
    v.push(0xFF);
    v
}

/// dir +1 = far, -1 = near, 0 = stop.
pub fn focus_drive(dir: i8, speed: u8) -> Vec<u8> {
    let p = speed.min(FOCUS_SPEED_MAX);
    let b = match dir {
        d if d > 0 => 0x20 | p,
        d if d < 0 => 0x30 | p,
        _ => 0x00,
    };
    vec![0x81, 0x01, 0x04, 0x08, b, 0xFF]
}

pub fn focus_direct(pos: u16) -> Vec<u8> {
    let mut v = vec![0x81, 0x01, 0x04, 0x48];
    v.extend_from_slice(&nib4(pos));
    v.push(0xFF);
    v
}

pub fn auto_focus(on: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x38, if on { 0x02 } else { 0x03 }, 0xFF]
}

/// Focus lock (PTZOptics vendor command). This app only ever sends `false`.
pub fn focus_lock(on: bool) -> Vec<u8> {
    vec![0x81, 0x0A, 0x04, 0x68, if on { 0x02 } else { 0x03 }, 0xFF]
}

pub fn preset_set(n: u8) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x3F, 0x01, n, 0xFF]
}
pub fn preset_recall(n: u8) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x3F, 0x02, n, 0xFF]
}
/// speed 1..=24
pub fn preset_speed(speed: u8) -> Vec<u8> {
    let s = speed.clamp(1, 24);
    vec![0x81, 0x01, 0x06, 0x01, ((s - 1) % 24) + 1, 0xFF]
}

pub fn ae_mode(code: u8) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x39, code, 0xFF]
}

fn direct(op: u8, v: u16) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, op, 0x00, 0x00, ((v >> 4) & 0xF) as u8, (v & 0xF) as u8, 0xFF]
}
pub fn shutter_direct(v: u16) -> Vec<u8> {
    direct(0x4A, v)
}
pub fn iris_direct(v: u16) -> Vec<u8> {
    direct(0x4B, v)
}
pub fn bright_direct(v: u16) -> Vec<u8> {
    direct(0x4D, v)
}
pub fn luminance_direct(v: u16) -> Vec<u8> {
    direct(0xA1, v)
}
pub fn contrast_direct(v: u16) -> Vec<u8> {
    direct(0xA2, v)
}
pub fn hue_direct(v: u16) -> Vec<u8> {
    direct(0x4F, v)
}

/// op: 0x0A shutter, 0x0B iris, 0x0D bright. up=true -> 02, false -> 03
pub fn exposure_step(op: u8, up: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, op, if up { 0x02 } else { 0x03 }, 0xFF]
}
/// On-screen menu: PTZOptics opens it with "recall preset 95" (0x14003a430).
pub fn osd_menu() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x3F, 0x02, 0x5F, 0xFF]
}
/// OSD enter / back (0x14003a3f0 / 0x14003a3b0).
pub fn osd_enter() -> Vec<u8> {
    vec![0x81, 0x01, 0x06, 0x06, 0x05, 0xFF]
}
pub fn osd_back() -> Vec<u8> {
    vec![0x81, 0x01, 0x06, 0x06, 0x04, 0xFF]
}
/// Motion sync on/off (0x14003a920).
pub fn motion_sync(on: bool) -> Vec<u8> {
    vec![0x81, 0x0A, 0x11, 0x13, if on { 0x02 } else { 0x03 }, 0xFF]
}

pub fn wb_mode(code: u8) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x35, code, 0xFF]
}
/// Manual white balance red / blue gain, 0..=255 (tested on the PT30X-SDI G2).
pub fn wb_red_gain(v: u16) -> Vec<u8> {
    direct(0x43, v.min(255))
}
pub fn wb_blue_gain(v: u16) -> Vec<u8> {
    direct(0x44, v.min(255))
}
/// Colour temperature value 0..=55 (= 2500 K .. 8000 K in 100 K steps); only used in
/// white balance mode 0x20. Tested: values above 0x37 are clamped by the camera.
pub fn wb_color_temp(v: u16) -> Vec<u8> {
    let v = v.min(COLOR_TEMP_MAX);
    vec![0x81, 0x01, 0x04, 0x20, ((v >> 4) & 0xF) as u8, (v & 0xF) as u8, 0xFF]
}
pub const COLOR_TEMP_MAX: u16 = 0x37;
pub fn color_temp_kelvin(v: u16) -> u32 {
    2500 + 100 * v.min(COLOR_TEMP_MAX) as u32
}
pub const WB_COLOR_TEMP: u8 = 0x20;
pub const WB_MANUAL: u8 = 0x05;

pub fn wb_one_push() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x10, 0x05, 0xFF]
}
pub fn flip(on: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x66, if on { 0x02 } else { 0x03 }, 0xFF]
}
pub fn mirror(on: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x61, if on { 0x02 } else { 0x03 }, 0xFF]
}

/// The camera values we keep in sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    PanTilt,
    Zoom,
    Focus,
    AutoFocus,
    AeMode,
    Shutter,
    Iris,
    Bright,
    WhiteBalance,
    Luminance,
    Contrast,
    Hue,
    Flip,
    Mirror,
    FocusLock,
    RedGain,
    BlueGain,
    ColorTemp,
}

pub const FIELD_COUNT: usize = 18;

pub const ALL_FIELDS: [Field; FIELD_COUNT] = [
    Field::PanTilt,
    Field::Zoom,
    Field::Focus,
    Field::AutoFocus,
    Field::AeMode,
    Field::Shutter,
    Field::Iris,
    Field::Bright,
    Field::WhiteBalance,
    Field::Luminance,
    Field::Contrast,
    Field::Hue,
    Field::Flip,
    Field::Mirror,
    Field::FocusLock,
    Field::RedGain,
    Field::BlueGain,
    Field::ColorTemp,
];

impl Field {
    pub fn index(self) -> usize {
        ALL_FIELDS.iter().position(|f| *f == self).unwrap()
    }

    pub fn inquiry(self) -> Vec<u8> {
        match self {
            Field::PanTilt => vec![0x81, 0x09, 0x06, 0x12, 0xFF],
            Field::Zoom => vec![0x81, 0x09, 0x04, 0x47, 0xFF],
            Field::Focus => vec![0x81, 0x09, 0x04, 0x48, 0xFF],
            Field::AutoFocus => vec![0x81, 0x09, 0x04, 0x38, 0xFF],
            Field::AeMode => vec![0x81, 0x09, 0x04, 0x39, 0xFF],
            Field::Shutter => vec![0x81, 0x09, 0x04, 0x4A, 0xFF],
            Field::Iris => vec![0x81, 0x09, 0x04, 0x4B, 0xFF],
            Field::Bright => vec![0x81, 0x09, 0x04, 0x4D, 0xFF],
            Field::WhiteBalance => vec![0x81, 0x09, 0x04, 0x35, 0xFF],
            Field::Luminance => vec![0x81, 0x09, 0x04, 0xA1, 0xFF],
            Field::Contrast => vec![0x81, 0x09, 0x04, 0xA2, 0xFF],
            Field::Hue => vec![0x81, 0x09, 0x04, 0x4F, 0xFF],
            Field::Flip => vec![0x81, 0x09, 0x04, 0x66, 0xFF],
            Field::Mirror => vec![0x81, 0x09, 0x04, 0x61, 0xFF],
            Field::FocusLock => vec![0x81, 0x09, 0x04, 0x68, 0xFF],
            Field::RedGain => vec![0x81, 0x09, 0x04, 0x43, 0xFF],
            Field::BlueGain => vec![0x81, 0x09, 0x04, 0x44, 0xFF],
            Field::ColorTemp => vec![0x81, 0x09, 0x04, 0x20, 0xFF],
        }
    }

    /// Expected total reply length (including 90 50 ... FF).
    pub fn reply_len(self) -> usize {
        match self {
            Field::PanTilt => 11,
            Field::Zoom
            | Field::Focus
            | Field::Shutter
            | Field::Iris
            | Field::Bright
            | Field::Luminance
            | Field::Contrast
            | Field::Hue
            | Field::RedGain
            | Field::BlueGain => 7,
            _ => 4,
        }
    }
}

/// Parsed inquiry answer.
#[derive(Clone, Copy, Debug)]
pub enum Value {
    PanTilt(i16, i16),
    Num(u16),
    Flag(bool),
    Code(u8),
}

pub fn parse_reply(field: Field, p: &[u8]) -> Option<Value> {
    if p.len() != field.reply_len() || p[0] != 0x90 || p[1] != 0x50 || *p.last()? != 0xFF {
        return None;
    }
    Some(match field {
        Field::PanTilt => Value::PanTilt(read_nib4(&p[2..6]) as i16, read_nib4(&p[6..10]) as i16),
        Field::Zoom | Field::Focus => Value::Num(read_nib4(&p[2..6])),
        Field::Shutter
        | Field::Iris
        | Field::Bright
        | Field::Luminance
        | Field::Contrast
        | Field::Hue
        | Field::RedGain
        | Field::BlueGain => {
            if p[2] != 0 || p[3] != 0 {
                return None;
            }
            Value::Num(((p[4] as u16 & 0xF) << 4) | (p[5] as u16 & 0xF))
        }
        Field::ColorTemp => Value::Num(p[2] as u16),
        Field::AutoFocus | Field::Flip | Field::Mirror | Field::FocusLock => match p[2] {
            0x02 => Value::Flag(true),
            0x03 => Value::Flag(false),
            _ => return None,
        },
        Field::AeMode | Field::WhiteBalance => Value::Code(p[2]),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum PacketKind {
    Ack,
    Completion,
    Error,
    Reply,
    Other,
}

pub fn classify(p: &[u8]) -> PacketKind {
    if p.len() < 3 || p[0] != 0x90 {
        return PacketKind::Other;
    }
    let hi = p[1] & 0xF0;
    match (hi, p.len()) {
        (0x40, 3) => PacketKind::Ack,
        (0x50, 3) => PacketKind::Completion,
        (0x60, _) => PacketKind::Error,
        (0x50, n) if n >= 4 => PacketKind::Reply,
        _ => PacketKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_pt() {
        let cmd = pan_tilt_absolute(5, 5, -2, 300);
        assert_eq!(cmd.len(), 15);
        let mut reply = vec![0x90, 0x50];
        reply.extend_from_slice(&cmd[6..14]);
        reply.push(0xFF);
        match parse_reply(Field::PanTilt, &reply) {
            Some(Value::PanTilt(p, t)) => {
                assert_eq!(p, -2);
                assert_eq!(t, 300)
            }
            _ => panic!(),
        }
    }
    #[test]
    fn classify_packets() {
        assert_eq!(classify(&[0x90, 0x41, 0xFF]), PacketKind::Ack);
        assert_eq!(classify(&[0x90, 0x51, 0xFF]), PacketKind::Completion);
        assert_eq!(classify(&[0x90, 0x50, 0x02, 0xFF]), PacketKind::Reply);
        assert_eq!(classify(&[0x90, 0x60, 0x02, 0xFF]), PacketKind::Error);
    }
}
