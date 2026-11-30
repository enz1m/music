//! Phone-only reducer code: the Back key.

use super::*;

impl MusicApp {
    /// Phone Back.
    pub(crate) fn phone_back(&mut self) -> Task<Message> {
        // a context menu / the titlebar overflow first, then the top surface (a modal —
        // a Settings page goes up to the page list first —, Now Playing, Search / Up
        // Next), then the page's own back (an album → Albums, …), then the first
        // section; at Home the compositor leaves the app
        if self.context_menu.is_some() {
            self.context_menu = None;
            return Task::none();
        }
        if self.titlebar_overflow_open {
            return self.update_inner(Message::TitlebarOverflow(false));
        }
        if self.rg_presentation.is_open()
            && !self.manage_feeds_open
            && !self.shortcuts_open
            && !self.eq_open
            && (self.settings_page_open || self.rg_mode_menu_open)
        {
            return self.update_inner(Message::SettingsStackedBack);
        }
        let surface_open = self.now_playing_open || self.view_before_modal.is_some();
        if let Some(task) = self.close_topmost_modal(enzui_core::modal::DismissCause::Escape) {
            return task;
        }
        if surface_open {
            return self.update_inner(Message::Dismiss);
        }
        if let Some((back, _)) = self.titlebar_model().back {
            return self.update_inner(back);
        }
        if self.current_view != View::Home {
            return self.update_inner(Message::SelectView(View::Home));
        }
        Task::none()
    }
}
