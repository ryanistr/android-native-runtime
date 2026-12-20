pub mod bench;
pub mod elf;
pub mod ir;
pub mod leaf;
pub mod translator;

pub use bench::{run_deterministic_benchmarks, BenchmarkReport, HostMetadata};
pub use elf::{
    build_minimal_elf64_aarch64, parse_elf64_aarch64, Elf64ProgramHeader, Elf64SectionHeader,
    ElfError, ParsedElf64AArch64, ELFCLASS64, ELFDATA2LSB, EM_AARCH64,
};
pub use ir::{decode_arm64_block, DecodeError, IrBlock, IrInstruction, IrOp, SimulatedCpuState};
pub use translator::{
    AotPassEngine, HybridTranslator, JitBaselineEngine, QemuUserBackend, TranslationOutput,
    TranslatorConfig, TranslatorError,
};

#[cfg(test)]
mod tests {
    use super::*;
    use application_storage::db::StateDb;
    use application_storage::layout::StorageLayout;
    use tempfile::TempDir;
    use translation_cache::{TranslationBackend, TranslationCacheStore};

    #[test]
    fn elf_parser_rejects_invalid_and_parses_valid_aarch64() {
        assert_eq!(parse_elf64_aarch64(b"not-elf"), Err(ElfError::TooSmall(7)));

        let mut bad_magic = vec![0u8; 64];
        assert_eq!(parse_elf64_aarch64(&bad_magic), Err(ElfError::InvalidMagic));

        bad_magic[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        bad_magic[4] = 1; // 32-bit
        assert_eq!(
            parse_elf64_aarch64(&bad_magic),
            Err(ElfError::UnsupportedClass(1))
        );

        bad_magic[4] = ELFCLASS64;
        bad_magic[5] = 2; // big-endian
        assert_eq!(
            parse_elf64_aarch64(&bad_magic),
            Err(ElfError::UnsupportedEndianness(2))
        );

        bad_magic[5] = ELFDATA2LSB;
        bad_magic[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86-64
        assert_eq!(
            parse_elf64_aarch64(&bad_magic),
            Err(ElfError::UnsupportedMachine(62))
        );

        let nop_ret = [0x1F, 0x20, 0x03, 0xD5, 0xC0, 0x03, 0x5F, 0xD6];
        let valid = build_minimal_elf64_aarch64(0x40_0000, &nop_ret);
        let parsed = parse_elf64_aarch64(&valid).unwrap();
        assert_eq!(parsed.entry_va, 0x40_0000);
        assert_eq!(parsed.code_bytes, nop_ret);
    }

    #[test]
    fn decode_and_simulate_arm64_arithmetic_and_memory() {
        // MOVZ X0, #10; MOVZ X1, #3; MUL X2, X0, X1; ADD X2, X2, #12; STR X2, [SP, #0]; LDR X3, [SP, #0]; SVC #0; RET
        let words: [u32; 8] = [
            0xD280_0140, // MOVZ X0, #10
            0xD280_0061, // MOVZ X1, #3
            0x9B01_7C02, // MUL X2, X0, X1
            0x9100_3042, // ADD X2, X2, #12
            0xF900_03E2, // STR X2, [SP, #0]
            0xF940_03E3, // LDR X3, [SP, #0]
            0xD400_0001, // SVC #0
            0xD65F_03C0, // RET
        ];
        let mut code = Vec::new();
        for w in words {
            code.extend_from_slice(&w.to_le_bytes());
        }

        let block = decode_arm64_block(0x1000, &code).unwrap();
        assert_eq!(block.instructions.len(), 8);

        let mut cpu = SimulatedCpuState::new(4096);
        cpu.sp = 512;
        cpu.execute_block(&block);
        assert_eq!(cpu.x[2], 42);
        assert_eq!(cpu.x[3], 42);
        assert_eq!(cpu.syscalls, vec![0]);

        assert!(JitBaselineEngine::lower_block(&block).is_err());
        assert!(AotPassEngine::optimize_and_lower(&block).is_err());
        let leaf=decode_arm64_block(0x1000,&[&code[..4],&code[28..]].concat()).unwrap();
        let jit_bytes = JitBaselineEngine::lower_block(&leaf).unwrap();
        let aot_bytes = AotPassEngine::optimize_and_lower(&leaf).unwrap();
        assert_eq!(jit_bytes,vec![0x48,0xb8,10,0,0,0,0,0,0,0,0xc3]);
        assert!(!jit_bytes.is_empty());
        assert_eq!(jit_bytes.last(), Some(&0xC3));
        assert_eq!(aot_bytes.last(), Some(&0xC3));
    }

    #[test]
    fn hybrid_translator_cold_vs_warm_cache() {
        let tmp = TempDir::new().unwrap();
        let layout = StorageLayout::new(tmp.path().to_path_buf());
        layout.ensure_initialized().unwrap();
        let db = StateDb::open(&layout.state_db_path()).unwrap();
        let cache = TranslationCacheStore::new(&db, &layout);

        let code = [0x1F, 0x20, 0x03, 0xD5, 0xC0, 0x03, 0x5F, 0xD6];
        let elf = build_minimal_elf64_aarch64(0x40_0000, &code);

        let translator = HybridTranslator::new(TranslatorConfig {
            backend: TranslationBackend::HybridAot,
            ..Default::default()
        })
        .unwrap();

        let cold = translator.translate_elf("com.anr.app", &elf, &cache).unwrap();
        assert!(!cold.cache_hit);
        assert_eq!(cold.x86_64_bytes, vec![0xC3]); // AOT strips NOP, leaves RET

        let warm = translator.translate_elf("com.anr.app", &elf, &cache).unwrap();
        assert!(warm.cache_hit);
        assert_eq!(warm.cache_key, cold.cache_key);
        assert_eq!(warm.x86_64_bytes, cold.x86_64_bytes);
    }

    #[test]
    fn deterministic_benchmarks_emit_json_and_markdown() {
        let report = run_deterministic_benchmarks("default").unwrap();
        assert!((report.frame_pacing_avg_fps - 60.0).abs() < 0.5);
        let json = report.to_json().unwrap();
        assert!(json.contains("\"active_profile\": \"default\""));
        let md = report.to_markdown();
        assert!(md.contains("# ANR Benchmark Report"));
        assert!(md.contains("Cold JIT Translation"));
    }

    #[test]
    fn adv_bt_01_cold_warm_instruction_count_match() {
        let tmp = TempDir::new().unwrap();
        let layout = StorageLayout::new(tmp.path().to_path_buf());
        layout.ensure_initialized().unwrap();
        let db = StateDb::open(&layout.state_db_path()).unwrap();
        let cache = TranslationCacheStore::new(&db, &layout);
        let translator = HybridTranslator::new(TranslatorConfig::default()).unwrap();

        let mut code = Vec::new();
        code.extend_from_slice(&0xD280_0540u32.to_le_bytes()); // MOVZ X0, #42
        code.extend_from_slice(&0xD65F_03C0u32.to_le_bytes()); // RET
        code.extend_from_slice(&0xD503_201Fu32.to_le_bytes()); // trailing NOP
        code.extend_from_slice(&0xD503_201Fu32.to_le_bytes()); // trailing NOP
        let elf = build_minimal_elf64_aarch64(0x40_0000, &code);

        let cold = translator.translate_elf("com.anr.bt01", &elf, &cache).unwrap();
        let warm = translator.translate_elf("com.anr.bt01", &elf, &cache).unwrap();
        assert!(!cold.cache_hit);
        assert!(warm.cache_hit);
        assert_eq!(cold.instruction_count, warm.instruction_count);
        assert_eq!(cold.instruction_count, 2);
    }

    #[test]
    fn adv_bt_02_overflow_and_invalid_movz_guards() {
        let mut cpu = SimulatedCpuState::new(64);
        cpu.x[0] = u64::MAX - 4;
        let block = IrBlock {
            entry_va: 0x1000,
            instructions: vec![IrInstruction {
                guest_va: 0x1000,
                raw_word: 0,
                op: IrOp::LdrUoff {
                    rt: 1,
                    rn: 0,
                    byte_offset: 8,
                },
            }],
        };
        cpu.execute_block(&block);
        assert_eq!(cpu.x[1], 0);

        // 32-bit MOVZ W0, #1, LSL #32 (sf=0, hw=2) must be rejected
        let invalid_movz = 0x52C0_0020u32;
        assert!(decode_arm64_block(0x1000, &invalid_movz.to_le_bytes()).is_err());
    }
}
