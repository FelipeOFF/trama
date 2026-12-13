//! The agents the Trama installs from the ACP registry, each with the policy its registry entry
//! has to follow, as the reference's `acp_client::allowlist` (L141).

/// What the Trama accepts from the registry entry of one agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// The agent's id in the registry, as `claude-acp`.
    pub id: &'static str,
    /// The agent's name in the messages, as `Claude Agent`.
    pub name: &'static str,
    /// The exact npm package the registry has to list, when the agent can come from npm.
    pub npm_package: Option<&'static str>,
    /// The `bin` of the npm package that starts the agent; without it, the package's first one.
    pub npm_bin: Option<&'static str>,
    /// The prefixes a release archive can start with, once its URL is normalized; empty when the
    /// agent cannot come as a binary.
    pub releases: &'static [&'static str],
    /// The oldest version the Trama accepts, as major, minor and patch.
    pub minimum: (u64, u64, u64),
}

impl Policy {
    /// The oldest version the Trama accepts.
    pub const fn minimum_version(&self) -> semver::Version {
        semver::Version::new(self.minimum.0, self.minimum.1, self.minimum.2)
    }
}

/// The Claude Agent (`claude-agent-acp`), from its GitHub releases or npm, 0.100.0 or newer.
pub const CLAUDE_AGENT: Policy = Policy {
    id: super::AGENT_ID,
    name: "Claude Agent",
    npm_package: Some(super::NPM_PACKAGE),
    npm_bin: Some("claude-agent-acp"),
    releases: &[super::RELEASES_URL],
    minimum: (0, 100, 0),
};

/// Codex, through its ACP adapter (`codex-acp`).
pub const CODEX: Policy = Policy {
    id: "codex-acp",
    name: "Codex",
    npm_package: Some("@agentclientprotocol/codex-acp"),
    npm_bin: Some("codex-acp"),
    releases: &["https://github.com/agentclientprotocol/codex-acp/releases/download/"],
    minimum: (0, 0, 0),
};

/// The Gemini CLI, which speaks ACP itself with `--acp`.
pub const GEMINI: Policy = Policy {
    id: "gemini",
    name: "Gemini CLI",
    npm_package: Some("@google/gemini-cli"),
    npm_bin: Some("gemini"),
    releases: &[],
    minimum: (0, 0, 0),
};

/// Google Antigravity, through its ACP server, only as a binary from Google's public bucket of the
/// Antigravity CLI (#237) or from the older extension releases.
pub const ANTIGRAVITY: Policy = Policy {
    id: "antigravity-acp",
    name: "Google Antigravity",
    npm_package: None,
    npm_bin: None,
    releases: &[
        "https://storage.googleapis.com/antigravity-public/",
        "https://dl.google.com/agy-extensions/releases/",
    ],
    minimum: (0, 0, 0),
};

/// Kimi Code, which speaks ACP itself with `acp`.
pub const KIMI_CODE: Policy = Policy {
    id: "kimi-code",
    name: "Kimi Code",
    npm_package: Some("@moonshot-ai/kimi-code"),
    npm_bin: Some("kimi"),
    releases: &[],
    minimum: (0, 0, 0),
};

/// Grok Build, xAI's coding agent, which speaks ACP itself with `agent stdio` (L180).
pub const GROK_BUILD: Policy = Policy {
    id: "grok-build",
    name: "Grok Build",
    npm_package: Some("@xai-official/grok"),
    npm_bin: Some("grok"),
    releases: &[],
    minimum: (0, 0, 0),
};

/// Every agent the Trama installs from the registry.
pub const POLICIES: [Policy; 6] = [
    CLAUDE_AGENT,
    CODEX,
    GEMINI,
    ANTIGRAVITY,
    KIMI_CODE,
    GROK_BUILD,
];

/// The policy of the agent with this registry id.
pub fn policy_for_agent(id: &str) -> Option<&'static Policy> {
    POLICIES.iter().find(|policy| policy.id == id)
}
