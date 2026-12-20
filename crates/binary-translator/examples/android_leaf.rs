//! Run the freestanding Android compiler fixture from scripts/test_android_leaf.sh.
fn main() {
    let path = std::env::args_os()
        .nth(1)
        .expect("expected an Android AArch64 ELF");
    let elf = std::fs::read(path).unwrap();
    for x in [0, 5, 16384, u64::MAX] {
        let y = binary_translator::leaf::execute_leaf(&elf, x).unwrap();
        assert_eq!(y, x.wrapping_add(37));
        println!(
            "Android ARM64 step({x}) = {y} on {}",
            std::env::consts::ARCH
        );
    }
}
