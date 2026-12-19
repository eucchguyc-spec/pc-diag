//! Local search. Keep the native channel record number distinct from event
//! codes, filenames, timestamps and the synthetic timeline identity.
use crate::state::{Lang, Page};
use eframe::egui::{self, Context, Id, Key, Ui};

fn focus_id(page: Page) -> Id {
    Id::new(("find-on-page", page))
}

pub(crate) fn request(ctx: &Context, page: Page) {
    ctx.data_mut(|d| d.insert_temp(focus_id(page), true));
}

pub(crate) fn focus(ui: &Ui, page: Page, input: &egui::Response) {
    if ui
        .data_mut(|d| d.remove_temp::<bool>(focus_id(page)))
        .unwrap_or(false)
    {
        input.request_focus();
        input.scroll_to_me(Some(egui::Align::Center));
    }
}

#[derive(Default)]
pub(crate) struct Search {
    pub text: String,
    pub step: i8,
}

impl Search {
    pub fn show(&mut self, ui: &mut Ui, page: Page, l: Lang, hint: &str, width: f32) -> bool {
        let response = ui.add_sized(
            egui::vec2(width, 26.),
            egui::TextEdit::singleline(&mut self.text)
                .char_limit(120)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        focus(ui, page, &response);
        self.step = 0;
        if page == Page::Timeline
            && (response.has_focus() || response.lost_focus())
            && ui.input(|i| i.key_pressed(Key::Enter))
        {
            self.step = if ui.input(|i| i.modifiers.shift) {
                -1
            } else {
                1
            };
            response.request_focus();
        }
        let changed = response.changed();
        let esc = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
        response.on_hover_text(l.t(
            "Ctrl+F 搜尋，多個字詞以空格分隔，Esc 清除",
            "Ctrl+F to find, spaces match all terms, Esc to clear",
        ));
        if !self.text.is_empty()
            && (ui
                .small_button("×")
                .on_hover_text(l.t("清除搜尋", "Clear search"))
                .clicked()
                || esc)
        {
            self.text.clear();
            return true;
        }
        changed
    }
    pub fn tokens(&self) -> Tokens {
        Tokens::parse(&self.text)
    }
}

pub(crate) struct Tokens {
    words: Vec<String>,
    record: Option<u64>,
    valid: bool,
}
impl Tokens {
    pub fn empty(&self) -> bool {
        self.valid && self.words.is_empty() && self.record.is_none()
    }
    pub fn parse(text: &str) -> Self {
        let mut result = Self {
            words: vec![],
            record: None,
            valid: true,
        };
        for token in text.split_whitespace() {
            if let Some(raw) = token.strip_prefix('#')
                && !raw.is_empty()
                && raw.bytes().all(|b| b.is_ascii_digit())
            {
                if let Ok(id) = raw.parse::<u64>() {
                    if result.record.is_some_and(|r| r != id) {
                        result.valid = false
                    }
                    result.record = Some(id);
                } else {
                    result.valid = false
                }
            } else {
                result.words.push(token.to_lowercase());
            }
        }
        result
    }

    pub fn matches(&self, record: Option<u64>, fields: impl FnOnce() -> String) -> bool {
        if !self.valid || self.record.is_some() && self.record != record {
            return false;
        }
        if self.words.is_empty() {
            return true;
        }
        let hay = fields().to_lowercase();
        self.words.iter().all(|word| hay.contains(word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_supports_multilingual_terms_and_exact_record_numbers() {
        let fields = || "Microsoft-Windows-Kernel-Power 41 System 電源 #123".to_owned();
        let q = Tokens::parse("SYSTEM  電源 kernel-powER #00123");
        assert!(q.matches(Some(123), fields));
        assert!(!q.matches(Some(1230), fields));
        assert!(!q.matches(None, fields));
        assert!(!Tokens::parse("#123 #456").matches(Some(123), fields));
        assert!(!Tokens::parse("#18446744073709551616").matches(None, fields));
        assert!(Tokens::parse("  ").matches(None, || panic!("no scan for an empty query")));
        assert!(Tokens::parse("DIMM #A").matches(None, || "DIMM #A".into()));
    }

    #[test]
    fn cross_page_links_do_not_survive_capture_replacement() {
        let mut s = crate::state::State::default();
        s.reveal(Page::Timeline, 20);
        s.snapshot_generation += 1;
        assert!(s.take_link(Page::Timeline).is_none());
        s.reveal(Page::Events, 5);
        assert_eq!(s.take_link(Page::Events), Some(5));
        assert!(s.take_link(Page::Events).is_none());
    }
}
