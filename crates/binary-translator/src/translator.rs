use crate::elf::{parse_elf64_aarch64, ElfError, ParsedElf64AArch64};
use crate::ir::{decode_arm64_block, DecodeError, IrBlock, IrOp};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;
use translation_cache::{
    sha256_hex, CacheKeyParams, TranslationBackend, TranslationCacheError, TranslationCacheStore,
};

#[derive(Debug, Error)]
pub enum TranslatorError {
    #[error("invalid translator configuration: {0}")]
    InvalidConfig(String),
    #[error("ELF parse error: {0}")]
    Elf(#[from] ElfError),
    #[error("AArch64 decode error: {0}")]
    Decode(#[from] DecodeError),
    #[error("translation cache error: {0}")]
    Cache(#[from] TranslationCacheError),
}

/// Runtime performance & backend configuration for `binary-translator` (`F-06`, `F-14`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslatorConfig {
    pub backend: TranslationBackend,
    pub cpu_threads: usize,
    pub memory_limit_mb: u64,
    pub cpu_affinity: Option<Vec<usize>>,
    pub translator_version: String,
}

impl Default for TranslatorConfig {
    fn default() -> Self {
        Self {
            backend: TranslationBackend::HybridAot,
            cpu_threads: 4,
            memory_limit_mb: 4096,
            cpu_affinity: None,
            translator_version: "0.1.0".to_string(),
        }
    }
}

impl TranslatorConfig {
    pub fn validate(&self) -> Result<(), TranslatorError> {
        if self.cpu_threads == 0 {
            return Err(TranslatorError::InvalidConfig(
                "cpu_threads must be >= 1".into(),
            ));
        }
        if self.memory_limit_mb < 256 {
            return Err(TranslatorError::InvalidConfig(
                "memory_limit_mb must be >= 256".into(),
            ));
        }
        if self.translator_version.trim().is_empty() {
            return Err(TranslatorError::InvalidConfig(
                "translator_version cannot be empty".into(),
            ));
        }
        Ok(())
    }
}

/// Baseline dynamic JIT lowering engine: emits x86-64 machine code bytes per IR block.
pub struct JitBaselineEngine;

impl JitBaselineEngine {
    pub fn lower_block(block: &IrBlock) -> Vec<u8> {
        let mut out = Vec::with_capacity(block.instructions.len() * 8);
        for insn in &block.instructions {
            emit_x86_64_op(&insn.op, &mut out);
        }
        out
    }
}

/// Ahead-of-time optimization & lowering engine: strips `NOP`s and lowers IR to x86-64 bytes.
pub struct AotPassEngine;

impl AotPassEngine {
    pub fn optimize_and_lower(block: &IrBlock) -> Vec<u8> {
        let mut out = Vec::with_capacity(block.instructions.len() * 6);
        for insn in &block.instructions {
            if matches!(insn.op, IrOp::Nop) {
                continue;
            }
            emit_x86_64_op(&insn.op, &mut out);
        }
        out
    }
}

/// Abstraction over `qemu-aarch64` / `qemu-aarch64-static` user-mode fallback backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QemuUserBackend {
    pub binary_path: Option<PathBuf>,
}

impl QemuUserBackend {
    pub fn probe() -> Self {
        let binary_path = ["/usr/bin/qemu-aarch64-static", "/usr/bin/qemu-aarch64"]
            .iter()
            .map(Path::new)
            .find(|p| p.exists())
            .map(Path::to_path_buf);
        Self { binary_path }
    }

    pub fn is_available(&self) -> bool {
        self.binary_path.is_some()
    }
}

fn emit_x86_64_op(op: &IrOp, out: &mut Vec<u8>) {
    match op {
        IrOp::Nop => out.push(0x90), // nop
        IrOp::MovImm { rd: _, imm } => {
            // mov rax, imm64 (REX.W + B8+rd + imm64)
            out.extend_from_slice(&[0x48, 0xB8]);
            out.extend_from_slice(&imm.to_le_bytes());
        }
        IrOp::AddImm { rd: _, rn: _, imm } => {
            // add rax, imm32 (48 05 imm32)
            out.extend_from_slice(&[0x48, 0x05]);
            out.extend_from_slice(&(*imm as u32).to_le_bytes());
        }
        IrOp::AddReg { .. } => {
            // add rax, rcx (48 01 C8)
            out.extend_from_slice(&[0x48, 0x01, 0xC8]);
        }
        IrOp::SubImm { rd: _, rn: _, imm } => {
            // sub rax, imm32 (48 2D imm32)
            out.extend_from_slice(&[0x48, 0x2D]);
            out.extend_from_slice(&(*imm as u32).to_le_bytes());
        }
        IrOp::SubReg { .. } => {
            // sub rax, rcx (48 29 C8)
            out.extend_from_slice(&[0x48, 0x29, 0xC8]);
        }
        IrOp::MulReg { .. } => {
            // imul rax, rcx (48 0F AF C1)
            out.extend_from_slice(&[0x48, 0x0F, 0xAF, 0xC1]);
        }
        IrOp::LdrUoff { byte_offset, .. } => {
            // mov rax, [rcx + disp32] (48 8B 81 disp32)
            out.extend_from_slice(&[0x48, 0x8B, 0x81]);
            out.extend_from_slice(&(*byte_offset as u32).to_le_bytes());
        }
        IrOp::StrUoff { byte_offset, .. } => {
            // mov [rcx + disp32], rax (48 89 81 disp32)
            out.extend_from_slice(&[0x48, 0x89, 0x81]);
            out.extend_from_slice(&(*byte_offset as u32).to_le_bytes());
        }
        IrOp::Branch { link, .. } => {
            if *link {
                // call rel32 (E8 00 00 00 00)
                out.extend_from_slice(&[0xE8, 0x00, 0x00, 0x00, 0x00]);
            } else {
                // jmp rel32 (E9 00 00 00 00)
                out.extend_from_slice(&[0xE9, 0x00, 0x00, 0x00, 0x00]);
            }
        }
        IrOp::Svc { .. } => {
            // syscall (0F 05)
            out.extend_from_slice(&[0x0F, 0x05]);
        }
        IrOp::Ret { .. } => {
            // ret (C3)
            out.push(0xC3);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationOutput {
    pub cache_key: String,
    pub cache_hit: bool,
    pub backend: TranslationBackend,
    pub entry_va: u64,
    pub instruction_count: usize,
    pub x86_64_bytes: Vec<u8>,
}

/// Hybrid AOT/JIT translator integrated with `TranslationCacheStore`.
pub struct HybridTranslator {
    config: TranslatorConfig,
}

impl HybridTranslator {
    pub fn new(config: TranslatorConfig) -> Result<Self, TranslatorError> {
        config.validate()?;
        Ok(Self { config })
    }

    pub fn config(&self) -> &TranslatorConfig {
        &self.config
    }

    /// Translate an ELF64 AArch64 binary, checking `TranslationCacheStore` first for warm hits
    /// and storing newly translated x86-64 code on cold misses.
    pub fn translate_elf(
        &self,
        package_name: &str,
        elf_bytes: &[u8],
        cache: &TranslationCacheStore<'_>,
    ) -> Result<TranslationOutput, TranslatorError> {
        let parsed: ParsedElf64AArch64 = parse_elf64_aarch64(elf_bytes)?;
        let binary_sha256 = sha256_hex(elf_bytes);
        let key_params = CacheKeyParams::new(
            package_name,
            binary_sha256,
            "arm64-v8a",
            self.config.backend,
        )
        .with_translator_version(&self.config.translator_version);
        let cache_key = key_params.derive_key()?;

        if let Some(cached) = cache.get(&key_params)? {
            let ir_block = decode_arm64_block(parsed.code_va, &parsed.code_bytes)?;
            return Ok(TranslationOutput {
                cache_key,
                cache_hit: true,
                backend: self.config.backend,
                entry_va: parsed.entry_va,
                instruction_count: ir_block.instructions.len(),
                x86_64_bytes: cached.payload,
            });
        }

        let ir_block = decode_arm64_block(parsed.code_va, &parsed.code_bytes)?;
        let x86_64_bytes = match self.config.backend {
            TranslationBackend::DynamicJit => JitBaselineEngine::lower_block(&ir_block),
            TranslationBackend::HybridAot => AotPassEngine::optimize_and_lower(&ir_block),
            TranslationBackend::QemuUser => {
                // Record IR-lowered stub bytes when QEMU user mode is selected in cacheable form.
                JitBaselineEngine::lower_block(&ir_block)
            }
        };

        cache.put(&key_params, &x86_64_bytes)?;

        Ok(TranslationOutput {
            cache_key,
            cache_hit: false,
            backend: self.config.backend,
            entry_va: parsed.entry_va,
            instruction_count: ir_block.instructions.len(),
            x86_64_bytes,
        })
    }
}
