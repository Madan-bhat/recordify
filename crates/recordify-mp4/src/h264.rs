//! H.264 Annex-B / AVCC helpers.

pub fn is_annex_b(data: &[u8]) -> bool {
    data.starts_with(&[0, 0, 0, 1]) || data.starts_with(&[0, 0, 1])
}

/// Split Annex-B into raw NAL units (no start codes).
pub fn annex_b_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        let start = if data[i..].starts_with(&[0, 0, 0, 1]) {
            i + 4
        } else if data[i..].starts_with(&[0, 0, 1]) {
            i + 3
        } else {
            i += 1;
            continue;
        };
        let mut end = start;
        while end + 3 < data.len()
            && !data[end..].starts_with(&[0, 0, 0, 1])
            && !data[end..].starts_with(&[0, 0, 1])
        {
            end += 1;
        }
        if end + 3 >= data.len() {
            end = data.len();
        }
        if end > start {
            nals.push(&data[start..end]);
        }
        i = end;
    }
    nals
}

/// Convert Annex-B or already-AVCC data into length-prefixed AVCC.
pub fn to_avcc(data: &[u8], annex_b: bool) -> Vec<u8> {
    if !annex_b && !is_annex_b(data) {
        return data.to_vec();
    }
    let nals = annex_b_nals(data);
    let mut out = Vec::with_capacity(data.len() + 16);
    for nal in nals {
        let len = nal.len() as u32;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

/// Iterate AVCC length-prefixed NALs.
pub fn avcc_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut i = 0;
    while i + 4 <= data.len() {
        let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
        i += 4;
        if i + len > data.len() {
            break;
        }
        nals.push(&data[i..i + len]);
        i += len;
    }
    nals
}

pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map(|b| b & 0x1f).unwrap_or(0)
}

/// Build an AVCDecoderConfigurationRecord from SPS/PPS NALs.
pub fn build_avcc(sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if sps.len() < 4 {
        return None;
    }
    let mut out = Vec::with_capacity(11 + sps.len() + pps.len());
    out.push(1); // configurationVersion
    out.push(sps[1]); // AVCProfileIndication
    out.push(sps[2]); // profile_compatibility
    out.push(sps[3]); // AVCLevelIndication
    out.push(0xff); // lengthSizeMinusOne = 3
    out.push(0xe1); // numOfSequenceParameterSets = 1
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1); // numOfPictureParameterSets
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    Some(out)
}

pub fn find_sps_pps(frames: &[&[u8]], annex_b: bool) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut sps = None;
    let mut pps = None;
    for frame in frames {
        let nals = if annex_b || is_annex_b(frame) {
            annex_b_nals(frame)
        } else {
            avcc_nals(frame)
        };
        for nal in nals {
            match nal_type(nal) {
                7 if sps.is_none() => sps = Some(nal.to_vec()),
                8 if pps.is_none() => pps = Some(nal.to_vec()),
                _ => {}
            }
        }
        if sps.is_some() && pps.is_some() {
            break;
        }
    }
    Some((sps?, pps?))
}
