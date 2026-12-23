//! The frame time stamp of DXGI, and how a session puts it on its own counter (ADR-34).
//!
//! `IDXGISwapChain::GetFrameStatistics` says when the display last showed a frame, as a value of
//! `QueryPerformanceCounter`. A program sets the two side by side, so under `scale_qpc` a stamp left alone is
//! a second counter in the same process, one that never leaves the real rate. A game engine works out from it
//! how long a frame took: measured 2026-12-23 on Unity 2022.3 at x10, every clock of the game ran ten times as
//! fast and the gameplay stayed at x1.
//!
//! DXGI exports no such function. It is a COM method, so the core finds its address in its own copy of the
//! library (`chrono_mech`) and hands over where in the file it lies. The hook uses that only in a library of
//! the very same build.
//!
//! Everything here is pure and allocates nothing: the hook reads it from a detour.

use crate::pe_optional_header;

/// Which build of a library an image is: the time stamp and the size its own headers carry. Windows gives both
/// from the file, so two processes that loaded one file read the same pair.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageBuild {
    pub time_stamp: u32,
    pub size: u32,
}

impl ImageBuild {
    /// The build named by the bytes at the start of a loaded image, or `None` when they do not read as an
    /// image's headers.
    pub fn of(headers: &[u8]) -> Option<ImageBuild> {
        let optional = pe_optional_header(headers)?;
        let u32_at = |at: usize| headers.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        // `TimeDateStamp` is the second field of the 20-byte file header that ends where the optional header
        // starts. `SizeOfImage` sits at one offset in both kinds of optional header.
        Some(ImageBuild { time_stamp: u32_at(optional - 16)?, size: u32_at(optional + 56)? })
    }
}

/// Where `IDXGISwapChain::GetFrameStatistics` lies in the `dxgi.dll` of this machine, and in which build of it.
/// All zeros when the core could not tell.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameStatsSite {
    /// The function's distance from the start of the image.
    pub offset: u32,
    pub build: ImageBuild,
}

impl FrameStatsSite {
    /// The function's address in the image loaded at `base` with these `headers`. `None` for another build,
    /// where the offset would point into the middle of other code: a program may bring a `dxgi.dll` of its
    /// own.
    pub fn address_in(&self, base: usize, headers: &[u8]) -> Option<usize> {
        let same_build = ImageBuild::of(headers) == Some(self.build);
        (self.offset != 0 && self.offset < self.build.size && same_build).then(|| base.saturating_add(self.offset as usize))
    }
}

/// A real counter stamp on the session's counter: as far from the session's now as it really is from the real
/// one. Zero stays zero, which is how DXGI says it has no stamp.
///
/// The distance is not multiplied. A stamp is routinely a frame or two old, and in a window it can stand still
/// for a while. Put through the same multiplication as the counter, those few milliseconds became long frames
/// at x10, and the engine cut them down to its limit: the game ran between x2.7 and x6. With the distance kept
/// it ran between x9.5 and x10 (measured 2026-12-23, Unity 2022.3). A stamp and the counter also stay in order,
/// and one stamp after another never steps back at any speed from x1 up.
///
/// That holds at the end of the axis too, where the counter stands still: a stamp given again is older each
/// time, so behind such a counter it would step back, and it stands at the end with it instead.
pub fn stamp_on_counter(session_now: i64, real_now: i64, stamp: i64) -> i64 {
    match (stamp, session_now) {
        (0, _) => 0,
        (_, i64::MAX) => i64::MAX,
        _ => session_now.saturating_add(stamp.saturating_sub(real_now)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dur_qpc_at;

    const BUILD: ImageBuild = ImageBuild { time_stamp: 0x1234_5678, size: 0x10_0000 };

    /// The start of an image whose PE header lies at `pe`, with this build in it.
    fn headers(pe: usize, magic: u16, build: ImageBuild) -> Vec<u8> {
        let mut h = vec![0u8; 0x800];
        h[..2].copy_from_slice(b"MZ");
        h[0x3C..0x40].copy_from_slice(&(pe as u32).to_le_bytes());
        h[pe..pe + 4].copy_from_slice(b"PE\0\0");
        h[pe + 8..pe + 12].copy_from_slice(&build.time_stamp.to_le_bytes());
        h[pe + 24..pe + 26].copy_from_slice(&magic.to_le_bytes());
        h[pe + 24 + 56..pe + 24 + 60].copy_from_slice(&build.size.to_le_bytes());
        h
    }

    #[test]
    fn an_image_names_its_build_in_either_optional_header() {
        assert_eq!(ImageBuild::of(&headers(0x80, 0x20B, BUILD)), Some(BUILD));
        assert_eq!(ImageBuild::of(&headers(0xF8, 0x10B, BUILD)), Some(BUILD));
        assert_eq!(ImageBuild::of(&headers(0x80, 0x107, BUILD)), None, "neither kind of optional header");
        assert_eq!(ImageBuild::of(b"MZ"), None);
        assert_eq!(ImageBuild::of(&headers(0x3C0, 0x20B, BUILD)[..0x3E0]), None, "headers that end too soon");
    }

    /// A detour at an address that is not the function's breaks the program, so anything but the build the
    /// core measured gives no address.
    #[test]
    fn the_function_is_found_only_in_the_build_it_was_measured_in() {
        let site = FrameStatsSite { offset: 0x3_2AE0, build: BUILD };
        let same = headers(0x80, 0x20B, BUILD);
        assert_eq!(site.address_in(0x7000_0000, &same), Some(0x7003_2AE0));
        for other in [ImageBuild { time_stamp: 1, ..BUILD }, ImageBuild { size: 0x11_0000, ..BUILD }] {
            assert_eq!(site.address_in(0x7000_0000, &headers(0x80, 0x20B, other)), None, "{other:?}");
        }
        assert_eq!(FrameStatsSite::default().address_in(0x7000_0000, &same), None, "the core could not tell");
        assert_eq!(FrameStatsSite { offset: BUILD.size, ..site }.address_in(0, &same), None, "past the image");
    }

    /// The age of a stamp is what it really is, at every speed, ahead of now as well as behind it.
    #[test]
    fn a_stamp_keeps_its_real_distance_from_now() {
        assert_eq!(stamp_on_counter(50_000, 1_000, 990), 49_990);
        assert_eq!(stamp_on_counter(50_000, 1_000, 1_020), 50_020, "a frame still to come");
        assert_eq!(stamp_on_counter(1_000, 1_000, 990), 990, "a session at x1 moves nothing");
        assert_eq!(stamp_on_counter(50_000, 1_000, 0), 0, "no stamp is no stamp");
        assert_eq!(stamp_on_counter(i64::MAX, 0, 5), i64::MAX, "the end of the axis holds");
    }

    /// Frame by frame, the stamps follow the session's rate and never step back - also where the display stands
    /// still and DXGI gives one stamp several times.
    #[test]
    fn stamps_follow_the_session_rate_and_never_step_back() {
        const FRAME: i64 = 166_667;
        for rate in [1, 10, 60, 1440] {
            let session = |real: i64| dur_qpc_at(9_000_000, 1_000_000, rate, real);
            let (mut last, mut first) = (i64::MIN, None);
            for frame in 1..=600i64 {
                let now = 1_000_000 + frame * FRAME;
                // The display stands still for a quarter of a second in every two.
                let stamp = if frame % 120 < 15 { now - (frame % 120) * FRAME } else { now - 3_000 };
                let seen = stamp_on_counter(session(now), now, stamp);
                assert!(seen >= last, "x{rate}, frame {frame}: {seen} after {last}");
                last = seen;
                first.get_or_insert(seen);
            }
            let ran = (last - first.unwrap_or(last)) as f64 / (599 * FRAME) as f64;
            assert!((ran - rate as f64).abs() < 0.01, "x{rate} ran x{ran}");
        }
    }

    /// The counter of a session at x1 000 000 comes to the end of its axis in about eleven days and stands
    /// there. A stamp the display gives again and again walks up to that end with it, and stays.
    #[test]
    fn a_stamp_given_again_stands_still_at_the_end_of_the_axis() {
        let session = |real: i64| dur_qpc_at(i64::MAX - 2_500_000, 1_000, 100_000, real);
        let mut last = i64::MIN;
        for now in (1_000..1_100).step_by(10) {
            let seen = stamp_on_counter(session(now), now, 990);
            assert!(seen >= last, "at {now}: {seen} after {last}");
            last = seen;
        }
        assert_eq!(last, i64::MAX, "the walk came to the end of the axis");
        assert_eq!(stamp_on_counter(i64::MAX, 1_100, 0), 0, "no stamp is no stamp there as well");
    }
}
