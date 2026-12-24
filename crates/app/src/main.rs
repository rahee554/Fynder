use std::rc::Rc;
use slint::{ModelRc, SharedString, VecModel};
use search_core::DemoIndex;
slint::include_modules!();
fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    let mut index = DemoIndex::default();
    index.insert('E', r"E:\Projects\repo".into());
    index.insert('C', r"C:\Documents\repo-notes.txt".into());
    let weak = ui.as_weak();
    ui.on_search(move |q| {
        if let Some(ui) = weak.upgrade() {
            let rows: Vec<SharedString> = index.search(q.as_str()).into_iter().map(Into::into).collect();
            ui.set_results(ModelRc::from(Rc::new(VecModel::from(rows))));
        }
    });
    ui.run()
}
