//! Deep search: the full result table. Owner: SF-13b.
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::Arc;
use windows_platform::shell::icons::IconKey;

use crate::app::Look;
use crate::core::Core;
use crate::DeepSearchWindow;

pub struct Deep {
    window: DeepSearchWindow,
    #[allow(dead_code)]
    core: Arc<Core>,
}

impl Deep {
    pub fn new(core: Arc<Core>) -> Result<Rc<Deep>, slint::PlatformError> {
        Ok(Rc::new(Deep { window: DeepSearchWindow::new()?, core }))
    }
    /// Shows the window, brings it to the front and searches. `scope`: `E:` or a folder.
    pub fn open(&self, _text: &str, _scope: Option<String>) {}
    pub fn is_open(&self) -> bool {
        self.window.window().is_visible()
    }
    pub fn restyle(&self, look: &Look) {
        look.apply(&self.window);
    }
    /// `App::summary` changed.
    pub fn status_changed(&self) {}
    /// Files were created, renamed or removed. May come many times a second.
    pub fn index_changed(&self) {}
    pub fn icon_ready(&self, _key: &IconKey) {}
}
