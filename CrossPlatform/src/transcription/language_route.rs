//! Which model hears a dictation, and the language hint Cohere gets.

use crate::model::LocalModel;
use crate::settings::app_modes::PreferredLanguage;

/// Which model hears a dictation. `Rerouted` is explicit so the caller can log
/// or show it; the selected model is never swapped silently.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelRoute {
    Selected(LocalModel),
    Rerouted {
        selected: LocalModel,
        to: LocalModel,
    },
}

impl ModelRoute {
    pub fn model(self) -> LocalModel {
        match self {
            Self::Selected(model) | Self::Rerouted { to: model, .. } => model,
        }
    }
}

/// Sends Swedish to the one model that hears it. Cohere Transcribe 2.0 has no
/// Swedish (transcribe.cpp rejects `sv`), so forcing or auto-detecting there
/// would only turn Swedish speech into another language.
pub fn route_model(selected: LocalModel, language: PreferredLanguage) -> ModelRoute {
    if language == PreferredLanguage::Sv && !hears_swedish(selected) {
        ModelRoute::Rerouted {
            selected,
            to: LocalModel::ParakeetV3,
        }
    } else {
        ModelRoute::Selected(selected)
    }
}

fn hears_swedish(model: LocalModel) -> bool {
    match model {
        LocalModel::ParakeetV3 => true,
        LocalModel::Compact
        | LocalModel::CohereTranscribe2
        | LocalModel::CohereTranscribe2Nano
        | LocalModel::Nemotron => false,
    }
}

/// Clips shorter than 4 seconds are too short for reliable language detection.
#[cfg(target_os = "linux")]
const SHORT_CLIP_SAMPLES: usize = super::MODEL_SAMPLE_RATE as usize * 4;

/// The language Cohere is told for one decode: English for 1-2 word clips,
/// where auto-detect guesses wrong languages; auto-detect (null) otherwise.
#[cfg(target_os = "linux")]
pub(super) fn cohere_language(pcm_samples: usize) -> *const std::ffi::c_char {
    if pcm_samples < SHORT_CLIP_SAMPLES {
        c"en".as_ptr()
    } else {
        std::ptr::null()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_and_auto_keep_every_selected_model() {
        for language in [PreferredLanguage::En, PreferredLanguage::Auto] {
            for model in LocalModel::ALL {
                assert_eq!(route_model(model, language), ModelRoute::Selected(model));
            }
        }
    }

    #[test]
    fn swedish_leaves_non_swedish_models_for_parakeet_v3_explicitly() {
        for selected in [
            LocalModel::CohereTranscribe2,
            LocalModel::CohereTranscribe2Nano,
            LocalModel::Compact,
            LocalModel::Nemotron,
        ] {
            let route = route_model(selected, PreferredLanguage::Sv);
            let to = LocalModel::ParakeetV3;
            assert_eq!(route, ModelRoute::Rerouted { selected, to });
            assert_eq!(route.model(), to);
        }
        assert_eq!(
            route_model(LocalModel::ParakeetV3, PreferredLanguage::Sv),
            ModelRoute::Selected(LocalModel::ParakeetV3)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cohere_is_told_english_only_below_four_seconds() {
        let english = |samples| {
            let hint = cohere_language(samples);
            !hint.is_null() && unsafe { std::ffi::CStr::from_ptr(hint) } == c"en"
        };
        assert!(english(0));
        assert!(english(SHORT_CLIP_SAMPLES - 1));
        assert!(cohere_language(SHORT_CLIP_SAMPLES).is_null());
    }
}
