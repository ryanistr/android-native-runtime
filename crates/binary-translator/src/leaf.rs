//! Experimental one-argument integer leaf ABI. No ELF loader, JNI or host
//! syscalls. Only freshly lowered register instructions can reach executable
//! memory. Never execute bytes read from the translation cache.
use crate::{decode_arm64_block, parse_elf64_aarch64, JitBaselineEngine, TranslatorError};

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub fn execute_leaf(elf: &[u8], arg: u64) -> Result<u64, TranslatorError> {
    let parsed = parse_elf64_aarch64(elf)?;
    if parsed.entry_va != parsed.code_va || parsed.code_bytes.len() > 4096 {
        return Err(TranslatorError::Unsupported(
            "expected a single leaf at the start of .text".into(),
        ));
    }
    let block = decode_arm64_block(parsed.entry_va, &parsed.code_bytes)?;
    if block.instructions.len() * 4 != parsed.code_bytes.len() {
        return Err(TranslatorError::Unsupported(
            "unexpected instructions after return".into(),
        ));
    }
    // SysV argument 0 in RDI -> private X0 register in RAX.
    let mut code = vec![0x48, 0x89, 0xf8];
    code.extend(JitBaselineEngine::lower_block(&block)?);
    let n = code.len();
    // SAFETY: the strict lowering allowlist produces only arithmetic on RAX,
    // immediate loads, NOP and one terminal RET. The allocation is exclusive,
    // writable only for copying and executable only for the duration of the call.
    unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            n,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if ptr == libc::MAP_FAILED {
            return Err(TranslatorError::Unsupported(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), ptr.cast::<u8>(), n);
        if libc::mprotect(ptr, n, libc::PROT_READ | libc::PROT_EXEC) != 0 {
            let err = std::io::Error::last_os_error();
            libc::munmap(ptr, n);
            return Err(TranslatorError::Unsupported(err.to_string()));
        }
        let call: unsafe extern "C" fn(u64) -> u64 = std::mem::transmute(ptr);
        let value = call(arg);
        libc::munmap(ptr, n);
        Ok(value)
    }
}

#[cfg(all(test, target_arch = "x86_64", target_os = "linux"))]
mod tests {
    use super::*;
    fn elf(words: &[u32]) -> Vec<u8> {
        crate::build_minimal_elf64_aarch64(
            0x400000,
            &words
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn executes_arithmetic_and_rejects_non_leaf_code() {
        let ret = 0xd65f03c0;
        let add = 0x91009400;
        for n in [0, 5, u64::MAX] {
            assert_eq!(
                execute_leaf(&elf(&[add, ret]), n).unwrap(),
                n.wrapping_add(37)
            );
        }
        for words in [
            vec![0xd4000001, ret],
            vec![0x14000000, ret],
            vec![add],
            vec![ret, ret],
            vec![0xf94003e3, ret],
        ] {
            assert!(execute_leaf(&elf(&words), 1).is_err());
        }
    }
}
