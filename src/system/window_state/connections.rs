//! The active connection stays in the original settings fields so older installations
//! and in-flight turns keep their own endpoint, model and encrypted credential.
use super::{ai_preset_base_url, ShellSettings};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_SAVED_AI_CONNECTIONS: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConnection {
    pub name: String,
    pub preset: String,
    pub url: String,
    pub key: String,
    pub model: String,
    pub models: Vec<String>,
}

impl AiConnection {
    pub fn valid(&self) -> bool {
        let Ok(url) = reqwest::Url::parse(&self.url) else {
            return false;
        };
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && self.url.len() <= 512
            && (self.preset == "custom"
                || ai_preset_base_url(&self.preset) == Some(self.url.as_str()))
            && self.name.chars().count() <= 48
            && !self.name.chars().any(char::is_control)
            && (self.key.is_empty()
                || (self.key.len() <= 2048
                    && (self.key.starts_with("v1$") || self.key.starts_with("mem1$"))))
            && self.models.len() <= 151
            && self
                .models
                .iter()
                .chain([&self.model])
                .all(|m| m.len() <= 192 && !m.chars().any(char::is_control))
    }

    pub fn label(&self) -> String {
        connection_label(&self.preset, &self.url, &self.name)
    }
}

fn connection_label(preset: &str, url: &str, name: &str) -> String {
    let provider = match preset {
        "openai" => "OpenAI",
        "openrouter" => "OpenRouter",
        "deepseek" => "DeepSeek",
        "gemini" => "Gemini",
        "ollama" => "Ollama",
        "lmstudio" => "LM Studio",
        "zai" => "Z.ai",
        _ => {
            return {
                let host = reqwest::Url::parse(url)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .unwrap_or_else(|| "Custom".to_owned());
                if name.is_empty() {
                    host
                } else {
                    format!("{host} · {name}")
                }
            }
        }
    };
    if name.is_empty() {
        provider.to_owned()
    } else {
        format!("{provider} · {name}")
    }
}

#[derive(Serialize, Deserialize)]
pub enum ConnectionChange {
    Save { connection: AiConnection, new: bool },
    Pick { index: usize, model: String },
    Delete { index: usize },
}

impl ShellSettings {
    pub fn connection_label(&self) -> String {
        connection_label(&self.ai_preset, &self.ai_base_url, &self.ai_name)
    }

    pub fn active_connection(&self) -> AiConnection {
        AiConnection {
            name: self.ai_name.clone(),
            preset: self.ai_preset.clone(),
            url: self.ai_base_url.trim_end_matches('/').to_owned(),
            key: self.ai_encrypted_api_key.clone(),
            model: self.ai_model.clone(),
            models: self.ai_models.clone(),
        }
    }

    pub fn has_connection(&self) -> bool {
        !self.ai_model.is_empty()
            || !self.ai_encrypted_api_key.is_empty()
            || !self.ai_name.is_empty()
            || self.ai_base_url != ai_preset_base_url("ollama").unwrap()
    }

    fn activate(&mut self, c: AiConnection) {
        self.ai_name = c.name;
        self.ai_preset = c.preset;
        self.ai_base_url = c.url;
        self.ai_encrypted_api_key = c.key;
        self.ai_model = c.model;
        self.ai_models = c.models;
    }

    pub(super) fn change_connection(&mut self, change: ConnectionChange) {
        let current = self.active_connection();
        match change {
            ConnectionChange::Save { connection, new } => {
                if !connection.valid() || connection.model.is_empty() {
                    return;
                }
                // Never carry a protected key to a different origin or API path.
                if !connection.key.is_empty()
                    && std::iter::once(&current)
                        .chain(&self.ai_saved)
                        .any(|c| c.key == connection.key && c.url != connection.url)
                {
                    return;
                }
                if new && self.has_connection() {
                    self.ai_saved.insert(0, current);
                    self.ai_saved.truncate(MAX_SAVED_AI_CONNECTIONS);
                }
                self.activate(connection);
            }
            ConnectionChange::Pick { index, model } => {
                let mut next = if index == 0 {
                    current.clone()
                } else if let Some(c) = self.ai_saved.get(index - 1) {
                    c.clone()
                } else {
                    return;
                };
                if !next.valid() || (next.model != model && !next.models.contains(&model)) {
                    return;
                }
                if !next.model.is_empty()
                    && next.model != model
                    && !next.models.contains(&next.model)
                {
                    next.models.insert(0, next.model.clone());
                    next.models.truncate(151);
                }
                next.model = model;
                if index > 0 {
                    self.ai_saved[index - 1] = current;
                }
                self.activate(next);
            }
            ConnectionChange::Delete { index: 0 } => {
                // Deleting a key must not silently route a question to a different provider.
                self.ai_enabled = false;
                let next = if self.ai_saved.is_empty() {
                    Self::default().active_connection()
                } else {
                    self.ai_saved.remove(0)
                };
                self.activate(next);
            }
            ConnectionChange::Delete { index } => {
                if index <= self.ai_saved.len() {
                    self.ai_saved.remove(index - 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConnectionChange::*;
    fn change(cfg: &ShellSettings, action: ConnectionChange) -> ShellSettings {
        cfg.merged_with_patch(&serde_json::json!({"ai_connection_change":action}))
    }
    #[test]
    fn multiple_keys_and_providers_preserve_legacy_connection_and_isolate_models() {
        let legacy = ShellSettings {
            ai_enabled: true,
            ai_model: "old".into(),
            ai_encrypted_api_key: "v1$legacy".into(),
            ..Default::default()
        };
        let mut cfg = legacy.clone();
        for (name, preset) in [
            ("work", "openai"),
            ("home", "openai"),
            ("other", "deepseek"),
        ] {
            let connection = AiConnection {
                name: name.into(),
                preset: preset.into(),
                url: ai_preset_base_url(preset).unwrap().into(),
                key: format!("v1${name}"),
                model: "first".into(),
                models: vec![format!("{name}-model")],
            };
            cfg = change(
                &cfg,
                Save {
                    connection,
                    new: true,
                },
            );
        }
        let cfg: ShellSettings =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(cfg.ai_saved.len(), 3);
        assert_eq!(cfg.ai_saved[2], legacy.active_connection());
        assert_eq!(
            change(
                &cfg,
                Pick {
                    index: 1,
                    model: "work-model".into()
                }
            ),
            cfg
        );
        let picked = change(
            &cfg,
            Pick {
                index: 1,
                model: "home-model".into(),
            },
        );
        assert_eq!(picked.ai_encrypted_api_key, "v1$home");
        assert_eq!(picked.ai_preset, "openai");
        assert_eq!(picked.ai_model, "home-model");
        let removed = change(&picked, Delete { index: 0 });
        assert!(!removed.ai_enabled);
        assert!(!serde_json::to_string(&removed).unwrap().contains("v1$home"));
        assert!(removed.ai_saved.iter().any(|c| c.key == "v1$work"));
    }
    #[test]
    fn reject_plaintext_and_retargeted_keys() {
        let cfg = ShellSettings {
            ai_model: "local".into(),
            ai_encrypted_api_key: "v1$saved".into(),
            ..Default::default()
        };
        let mut c = cfg.active_connection();
        c.preset = "custom".into();
        c.url = "https://example.org/v1".into();
        for key in ["v1$saved", "plain"] {
            c.key = key.into();
            assert_eq!(
                change(
                    &cfg,
                    Save {
                        connection: c.clone(),
                        new: true
                    }
                ),
                cfg
            );
        }
    }
}
