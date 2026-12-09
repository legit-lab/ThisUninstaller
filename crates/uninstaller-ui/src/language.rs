use std::cell::Cell;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    English,
    Turkish,
}

thread_local! {
    static CURRENT: Cell<Language> = const { Cell::new(Language::English) };
}

pub fn set_language(language: Language) {
    CURRENT.set(language);
}

pub fn text<'a>(english: &'a str, turkish: &'a str) -> &'a str {
    match CURRENT.get() {
        Language::English => english,
        Language::Turkish => turkish,
    }
}
