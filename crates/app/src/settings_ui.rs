//! The settings window. Owner: SF-13c.
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::Arc;

use crate::app::Look;
use crate::core::Core;
use crate::SettingsWindow;

pub struct SettingsUi {
    window: SettingsWindow,
    #[allow(dead_code)]
    core: Arc<Core>,
}

impl SettingsUi {
    pub fn new(core: Arc<Core>) -> Result<Rc<SettingsUi>, slint::PlatformError> {
        Ok(Rc::new(SettingsUi { window: SettingsWindow::new()?, core }))
    }
    /// Shows the window on a page and brings it to the front.
    pub fn open(&self, page: i32) {
        self.window.set_page(page);
    }
    pub fn is_open(&self) -> bool {
        self.window.window().is_visible()
    }
    pub fn restyle(&self, look: &Look) {
        look.apply(&self.window);
    }
    /// `App::summary` changed.
    pub fn status_changed(&self) {}
    /// State or list of the volumes changed.
    pub fn volumes_changed(&self) {}
}
