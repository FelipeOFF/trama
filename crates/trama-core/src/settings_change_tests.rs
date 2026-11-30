// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use crate::evolution::{decode, encode};
use crate::{ChangedSetting, ContentBlock, MessageContent, SettingsChange, SettingsChangeScope};

#[test]
fn a_settings_change_keeps_its_file_keys_and_values_through_storage() {
    let blocks = vec![ContentBlock::Settings(SettingsChange {
        file: "/ws/.trama/settings.json".into(),
        scope: SettingsChangeScope::Workspace,
        keys: vec![
            ChangedSetting {
                key: "hooks.PreToolUse".to_owned(),
                value: Some(json!([{ "hooks": [{ "type": "command", "command": "./x.sh" }] }])),
            },
            ChangedSetting {
                key: "mcp.servers.docs".to_owned(),
                value: None,
            },
        ],
        barred: true,
    })];

    let (version, stored) = encode(&MessageContent {
        blocks: blocks.clone(),
    })
    .unwrap();

    assert_eq!(version, 10);
    let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        stored["blocks"][0],
        json!({
            "type": "settings",
            "file": "/ws/.trama/settings.json",
            "scope": "workspace",
            "keys": [
                {
                    "key": "hooks.PreToolUse",
                    "value": [{ "hooks": [{ "type": "command", "command": "./x.sh" }] }],
                },
                { "key": "mcp.servers.docs" },
            ],
            "barred": true,
        })
    );
    let read = decode::<MessageContent>(version, &stored.to_string()).unwrap();
    assert_eq!(read.value.blocks, blocks);
}

#[test]
fn content_from_before_the_settings_changes_still_reads() {
    let read =
        decode::<MessageContent>(5, r#"{"blocks": [{"type": "text", "text": "oi"}]}"#).unwrap();

    assert_eq!(
        read.value.blocks,
        [ContentBlock::Text {
            text: "oi".to_owned()
        }]
    );
    assert_eq!(read.evolved_from, Some(5));
}
