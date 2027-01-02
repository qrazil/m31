//! `M31_MEMORY_RETURN_MS` at build time (docs/allocator.md).

use crate::emit_c::memory_return;

#[test]
fn the_time_memory_is_kept_is_a_number_of_milliseconds() {
    assert_eq!(memory_return(""), Ok(None));
    assert_eq!(memory_return("0"), Ok(Some(0)));
    assert_eq!(memory_return("4294967295"), Ok(Some(u32::MAX)));
    for bad in ["-1", "+1", "1.5", "1s", " 1", "4294967296"] {
        assert!(memory_return(bad).unwrap_err().contains(bad), "{bad}");
    }
}
