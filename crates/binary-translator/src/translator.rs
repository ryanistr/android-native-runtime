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
    #[error("unsupported translation: {0}")]
    Unsupported(String),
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
    pub fn lower_block(block:&IrBlock)->Result<Vec<u8>,TranslatorError>{lower_leaf(block,false)}
}
pub struct AotPassEngine;
impl AotPassEngine{
    pub fn optimize_and_lower(block:&IrBlock)->Result<Vec<u8>,TranslatorError>{lower_leaf(block,true)}
}

// Private leaf ABI: X0 lives in RAX on entry and return. Never emit a host
// syscall, unresolved branch or a guess at the guest's memory mapping.
fn lower_leaf(block:&IrBlock,strip_nops:bool)->Result<Vec<u8>,TranslatorError>{
    let mut out=Vec::new();
    for (i,insn) in block.instructions.iter().enumerate(){
        match &insn.op {
            IrOp::Nop=>if !strip_nops{out.push(0x90)},
            IrOp::MovImm{rd:0,imm}=>{out.extend([0x48,0xb8]);out.extend(imm.to_le_bytes());}
            IrOp::AddImm{rd:0,rn:0,imm}|IrOp::SubImm{rd:0,rn:0,imm}=>{
                let n=i32::try_from(*imm).map_err(|_|TranslatorError::Unsupported("immediate overflow".into()))?;
                out.extend([0x48,if matches!(insn.op,IrOp::AddImm{..}){0x05}else{0x2d}]);out.extend(n.to_le_bytes());
            }
            IrOp::Ret{rn:30} if i+1==block.instructions.len()=>{out.push(0xc3);return Ok(out);}
            op=>return Err(TranslatorError::Unsupported(format!("{op:?}"))),
        }
    }
    Err(TranslatorError::Unsupported("missing final RET X30".into()))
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
        .with_translator_version(format!("leaf-v2:x86_64:baseline:{:?}",self.config));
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
            TranslationBackend::DynamicJit => JitBaselineEngine::lower_block(&ir_block)?,
            TranslationBackend::HybridAot => AotPassEngine::optimize_and_lower(&ir_block)?,
            TranslationBackend::QemuUser=>return Err(TranslatorError::Unsupported("QEMU execution cannot produce a translated block".into())),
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
