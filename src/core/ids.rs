//! RFC 9562 UUIDv7 (time-ordered) and an injectable clock, like `core/Ids.kt`.
use rand::RngCore;
use std::cell::Cell;

// Per thread, so parallel tests can each pin their own clock.
thread_local! { static FIXED_NOW: Cell<i64> = const { Cell::new(0) }; }

pub fn now_ms() -> i64 {
    let f = FIXED_NOW.with(|c| c.get());
    if f != 0 { return f; }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
/// Tests only: pin the clock (0 = real time).
pub fn fixed_ms() -> i64 { FIXED_NOW.with(|c| c.get()) }
pub fn set_now_ms(ms: i64) { FIXED_NOW.with(|c| c.set(ms)); }

/// ISO-8601 UTC like Kotlin's Instant.toString() (millisecond precision, trailing zeros dropped the same way).
pub fn iso() -> String { iso_of(now_ms()) }
pub fn iso_of(ms: i64) -> String {
    let dt = chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default();
    if ms % 1000 == 0 { dt.format("%Y-%m-%dT%H:%M:%SZ").to_string() } else { dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string() }
}

pub fn uuid_v7() -> String { uuid_v7_at(now_ms()) }
pub fn uuid_v7_at(now: i64) -> String {
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    for i in 0..6 { b[i] = ((now as u64) >> (40 - 8 * i)) as u8; }
    b[6] = (b[6] & 0x0F) | 0x70;
    b[8] = (b[8] & 0x3F) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn uuid_v7_sortable_unique() {
        let a = uuid_v7_at(1_000); let b = uuid_v7_at(2_000);
        assert!(a < b); assert_eq!(36, a.len()); assert_eq!(b'7', a.as_bytes()[14]);
        let set: std::collections::HashSet<String> = (0..1000).map(|_| uuid_v7()).collect();
        assert_eq!(1000, set.len());
    }
    #[test] fn iso_matches_kotlin_instant() {
        assert_eq!("2026-11-10T05:00:00Z", iso_of(1_794_286_800_000));
        assert_eq!("2026-11-10T05:00:00.120Z", iso_of(1_794_286_800_120));
    }
}
