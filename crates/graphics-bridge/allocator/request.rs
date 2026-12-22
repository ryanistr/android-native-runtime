pub fn valid(len: i32, count: i32) -> bool {
    (1..=65536).contains(&len) && (1..=64).contains(&count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_descriptor_before_allocating() {
        assert!(valid(256, 1));
        for len in [-1, 0, 65537, i32::MAX] {
            assert!(!valid(len, 1));
        }
    }

    #[test]
    fn bound_buffer_batch_before_hidl_conversion() {
        assert!(valid(256, 2));
        for count in [i32::MIN, -1, 0, 65, i32::MAX] {
            assert!(!valid(256, count));
        }
    }
}
