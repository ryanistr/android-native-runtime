use runtime_core::policy::{AntiCheatPolicyGate, PolicyAction, PolicyError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebViewCompatState {
    pub provider_package: String,
    pub chromium_abi: String,
    pub ready: bool,
}

impl Default for WebViewCompatState {
    fn default() -> Self {
        Self {
            provider_package: "com.android.webview".to_string(),
            chromium_abi: "x86_64".to_string(),
            ready: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OAuthFlowState {
    Idle,
    AwaitingBrowserRedirect { redirect_uri: String },
    TokenExchanged,
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroGCompatState {
    pub gmscore_provisioned: bool,
    pub gsf_provisioned: bool,
    pub play_store_provisioned: bool,
    pub signature_spoofing_enabled: bool,
}

impl Default for MicroGCompatState {
    fn default() -> Self {
        Self {
            gmscore_provisioned: false,
            gsf_provisioned: false,
            play_store_provisioned: false,
            // Strictly false: F-44 prohibits spoofing.
            signature_spoofing_enabled: false,
        }
    }
}

/// Google Services / MicroG / WebView / OAuth compatibility state (`F-09`).
/// Strictly enforces `AntiCheatPolicyGate` with zero spoofing or attestation fabrication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GmsCompatLayer {
    pub webview: WebViewCompatState,
    pub oauth: OAuthFlowState,
    pub microg: MicroGCompatState,
}

impl Default for GmsCompatLayer {
    fn default() -> Self {
        Self {
            webview: WebViewCompatState::default(),
            oauth: OAuthFlowState::Idle,
            microg: MicroGCompatState::default(),
        }
    }
}

impl GmsCompatLayer {
    pub fn evaluate_policy_action(action: PolicyAction) -> Result<(), PolicyError> {
        AntiCheatPolicyGate::evaluate(action)
    }

    pub fn begin_oauth_flow(&mut self, redirect_uri: impl Into<String>) {
        self.oauth = OAuthFlowState::AwaitingBrowserRedirect {
            redirect_uri: redirect_uri.into(),
        };
    }

    pub fn complete_oauth_flow(&mut self) {
        self.oauth = OAuthFlowState::TokenExchanged;
    }
}
