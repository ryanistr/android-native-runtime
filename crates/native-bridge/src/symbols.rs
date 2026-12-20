use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SymbolRegistryError {
    #[error("unsupported ABI pair: guest={guest}, host={host}")]
    UnsupportedAbiPair { guest: String, host: String },
    #[error("invalid symbol registration: {0}")]
    InvalidSymbol(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AbiKind {
    Arm64V8a,
    X86_64,
    ArmeabiV7a,
}

impl AbiKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Arm64V8a => "arm64-v8a",
            Self::X86_64 => "x86_64",
            Self::ArmeabiV7a => "armeabi-v7a",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SymbolDomain {
    Jni,
    Bionic,
    Vulkan,
    Gles,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarshaledSymbol {
    pub guest_symbol: String,
    pub host_symbol: String,
    pub domain: SymbolDomain,
    pub guest_abi: AbiKind,
    pub host_abi: AbiKind,
    pub arg_count: u8,
}

/// Registry mapping `arm64-v8a` Android guest symbols to `x86_64` host/Mesa/Bionic symbols (`F-08`).
#[derive(Debug, Clone, Default)]
pub struct SymbolRegistry {
    symbols: BTreeMap<String, MarshaledSymbol>,
}

impl SymbolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a registry pre-populated with baseline JNI, Bionic, Vulkan, GLES, and Audio symbols.
    pub fn with_core_symbols() -> Self {
        let mut reg = Self::new();
        let defaults = [
            ("JNI_CreateJavaVM", "anr_jni_create_java_vm", SymbolDomain::Jni, 3),
            ("JNI_GetCreatedJavaVMs", "anr_jni_get_created_java_vms", SymbolDomain::Jni, 3),
            ("__libc_init", "anr_bionic_libc_init", SymbolDomain::Bionic, 4),
            ("pthread_create", "anr_bionic_pthread_create", SymbolDomain::Bionic, 4),
            ("dlopen", "anr_bionic_dlopen", SymbolDomain::Bionic, 2),
            ("dlsym", "anr_bionic_dlsym", SymbolDomain::Bionic, 2),
            ("vkCreateInstance", "vkCreateInstance", SymbolDomain::Vulkan, 3),
            ("vkGetInstanceProcAddr", "vkGetInstanceProcAddr", SymbolDomain::Vulkan, 2),
            ("eglGetDisplay", "eglGetDisplay", SymbolDomain::Gles, 1),
            ("glDrawElements", "glDrawElements", SymbolDomain::Gles, 4),
            ("AAudioStreamBuilder_openStream", "anr_aaudio_open_stream", SymbolDomain::Audio, 2),
        ];
        for (guest, host, domain, args) in defaults {
            let _ = reg.register(MarshaledSymbol {
                guest_symbol: guest.to_string(),
                host_symbol: host.to_string(),
                domain,
                guest_abi: AbiKind::Arm64V8a,
                host_abi: AbiKind::X86_64,
                arg_count: args,
            });
        }
        reg
    }

    pub fn validate_abi_pair(guest: AbiKind, host: AbiKind) -> Result<(), SymbolRegistryError> {
        match (guest, host) {
            (AbiKind::Arm64V8a, AbiKind::X86_64) | (AbiKind::X86_64, AbiKind::X86_64) => Ok(()),
            _ => Err(SymbolRegistryError::UnsupportedAbiPair {
                guest: guest.as_str().to_string(),
                host: host.as_str().to_string(),
            }),
        }
    }

    pub fn register(&mut self, sym: MarshaledSymbol) -> Result<(), SymbolRegistryError> {
        if sym.guest_symbol.trim().is_empty() || sym.host_symbol.trim().is_empty() {
            return Err(SymbolRegistryError::InvalidSymbol(
                "guest_symbol and host_symbol must be non-empty".into(),
            ));
        }
        Self::validate_abi_pair(sym.guest_abi, sym.host_abi)?;
        self.symbols.insert(sym.guest_symbol.clone(), sym);
        Ok(())
    }

    pub fn lookup(&self, guest_symbol: &str) -> Option<&MarshaledSymbol> {
        self.symbols.get(guest_symbol)
    }

    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }
}
