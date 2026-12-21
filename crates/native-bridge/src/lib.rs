pub mod binder;
pub mod framework;
pub mod gms_compat;
pub mod native_bridge;
pub mod symbols;

pub use binder::{BinderReply, BinderTransaction, BinderTransport};
pub use framework::{FrameworkCompatRegistry, FrameworkSubsystem};
pub use gms_compat::{GmsCompatLayer, MicroGCompatState, OAuthFlowState, WebViewCompatState};
pub use native_bridge::{
    diagnose_apk_abis, AbiDiagnostic, GuestAbi, GuestAbiParseError, NativeBridgeStatus,
};
pub use symbols::{AbiKind, MarshaledSymbol, SymbolDomain, SymbolRegistry, SymbolRegistryError};

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_core::exit_codes::ExitCode;
    use runtime_core::policy::PolicyAction;

    #[test]
    fn framework_compat_aligns_with_minimal_distribution() {
        let mut reg = FrameworkCompatRegistry::default();
        assert!(reg.validate_distribution().is_ok());
        assert!(!reg.all_ready());
        reg.set_ready(FrameworkSubsystem::Art, true);
        assert!(reg.is_ready(FrameworkSubsystem::Art));
        assert_eq!(
            FrameworkSubsystem::Binder.to_core_service(),
            runtime_core::lifecycle::CoreService::Binder
        );
    }

    #[test]
    fn symbol_registry_lookup_and_abi_validation() {
        let mut reg = SymbolRegistry::with_core_symbols();
        assert!(reg.lookup("JNI_CreateJavaVM").is_some());
        assert!(reg.lookup("vkCreateInstance").is_some());

        let bad = MarshaledSymbol {
            guest_symbol: "foo".into(),
            host_symbol: "bar".into(),
            domain: SymbolDomain::Bionic,
            guest_abi: AbiKind::ArmeabiV7a,
            host_abi: AbiKind::X86_64,
            arg_count: 1,
        };
        assert!(reg.register(bad).is_err());
    }

    #[test]
    fn binder_transport_probes_and_transacts() {
        let request = BinderTransaction {
            handle: 1,
            code: 42,
            payload: b"ping".to_vec(),
        };
        assert!(BinderTransport::probe().transact(&request).is_err());
        let mut transport=BinderTransport::UserspaceMockBinder{transactions_handled:0};
        let reply=transport.transact(&request).unwrap();
        assert_eq!(reply.status_code, 0);
        assert_eq!(reply.payload, b"ping");
    }

    #[test]
    fn gms_compat_enforces_zero_spoofing_policy() {
        let mut gms = GmsCompatLayer::default();
        assert!(!gms.microg.signature_spoofing_enabled);

        gms.begin_oauth_flow("anr://oauth/callback");
        assert!(matches!(gms.oauth, OAuthFlowState::AwaitingBrowserRedirect { .. }));
        gms.complete_oauth_flow();
        assert_eq!(gms.oauth, OAuthFlowState::TokenExchanged);

        for forbidden in [
            PolicyAction::IntegritySpoof,
            PolicyAction::AttestationFabrication,
            PolicyAction::AntiCheatBypass,
            PolicyAction::DrmBypass,
        ] {
            let err = GmsCompatLayer::evaluate_policy_action(forbidden).unwrap_err();
            assert_eq!(err.exit_code(), ExitCode::PolicyViolation);
        }
        assert!(GmsCompatLayer::evaluate_policy_action(PolicyAction::AuthorizedDiagnostic).is_ok());
    }
}
