use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::formatting::{Formatting, Style};

use super::Settings;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PreferredLanguage {
    En,
    Sv,
    Auto,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeTagging {
    Enabled,
    #[default]
    Disabled,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct AppModeRule {
    pub app_id_contains: Option<String>,
    pub window_title_contains: Option<String>,
    pub formatting_enabled: Option<bool>,
    pub formatting_style: Option<Style>,
    pub language: Option<PreferredLanguage>,
    pub code_tagging: Option<CodeTagging>,
    /// Git worktree whose file names code tagging writes as paths.
    pub repo: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedAppMode {
    pub formatting: Formatting,
    pub language: Option<PreferredLanguage>,
    pub code_tagging: CodeTagging,
    pub repo: Option<PathBuf>,
}

impl Settings {
    /// Apply the first rule whose supplied selectors both match.
    pub fn resolve_for_app(
        &self,
        app_id: Option<&str>,
        window_title: Option<&str>,
    ) -> ResolvedAppMode {
        let mut resolved = ResolvedAppMode {
            formatting: self.formatting,
            language: None,
            code_tagging: CodeTagging::default(),
            repo: None,
        };
        if let Some(rule) = self
            .app_modes
            .iter()
            .find(|rule| rule.matches(app_id, window_title))
        {
            resolved.formatting.enabled = rule
                .formatting_enabled
                .unwrap_or(resolved.formatting.enabled);
            resolved.formatting.style = rule.formatting_style.unwrap_or(resolved.formatting.style);
            resolved.language = rule.language;
            resolved.code_tagging = rule.code_tagging.unwrap_or_default();
            resolved.repo = rule.repo.clone();
        }
        resolved
    }
}

impl AppModeRule {
    fn matches(&self, app_id: Option<&str>, window_title: Option<&str>) -> bool {
        (self.app_id_contains.is_some() || self.window_title_contains.is_some())
            && matches_selector(self.app_id_contains.as_deref(), app_id)
            && matches_selector(self.window_title_contains.as_deref(), window_title)
    }
}

fn matches_selector(pattern: Option<&str>, value: Option<&str>) -> bool {
    let Some(pattern) = pattern else { return true };
    let pattern = pattern.trim();
    !pattern.is_empty()
        && value.is_some_and(|value| value.to_lowercase().contains(&pattern.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_matching_rule_sets_only_its_overrides() {
        let settings: Settings = serde_json::from_str(
            r#"{
                "formatting":{"enabled":true,"style":"casual","structure":"lists"},
                "app_modes":[
                    {"app_id_contains":"code","window_title_contains":"Göteborg",
                     "formatting_enabled":false,"language":"sv","code_tagging":"enabled",
                     "repo":"/work/koett"},
                    {"app_id_contains":"CoDe","formatting_style":"formal","language":"en"}
                ]
            }"#,
        )
        .unwrap();
        let resolved = settings.resolve_for_app(Some("VSCode"), Some("GÖTEBORG - work"));
        assert!(!resolved.formatting.enabled);
        assert_eq!(resolved.formatting.style, Style::Casual);
        assert_eq!(
            resolved.formatting.structure,
            crate::formatting::Structure::Lists
        );
        assert_eq!(resolved.language, Some(PreferredLanguage::Sv));
        assert_eq!(resolved.code_tagging, CodeTagging::Enabled);
        assert_eq!(resolved.repo, Some(PathBuf::from("/work/koett")));

        let resolved = settings.resolve_for_app(Some("VSCode"), None);
        assert!(resolved.formatting.enabled);
        assert_eq!(resolved.formatting.style, Style::Formal);
        assert_eq!(resolved.language, Some(PreferredLanguage::En));
        assert_eq!(resolved.code_tagging, CodeTagging::Disabled);
        assert_eq!(resolved.repo, None);
    }

    #[test]
    fn empty_selectors_do_not_apply_everywhere() {
        let settings: Settings = serde_json::from_str(
            r#"{"app_modes":[{"formatting_enabled":true},{"app_id_contains":" ","language":"sv"}]}"#,
        )
        .unwrap();
        assert_eq!(
            settings.resolve_for_app(Some("anything"), None),
            ResolvedAppMode {
                formatting: settings.formatting,
                language: None,
                code_tagging: CodeTagging::Disabled,
                repo: None,
            }
        );
    }
}
